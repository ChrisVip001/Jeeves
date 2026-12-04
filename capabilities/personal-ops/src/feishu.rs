//! `feishu_send` — the second connector: a message into a Feishu/Lark chat or to a person.
//!
//! Three fences (allowlist → live switch → one approval per live send).
//! What differs is the transport: an app-identity `tenant_access_token`, fetched on
//! demand and cached **in memory only** — it expires in two hours and is derived from
//! the app secret, so writing another credential to disk would buy nothing.
//!
//! Identity boundary, stated plainly: messages go out **as the app**, which is what a
//! custom app can do. Acting as a specific user needs Feishu's OAuth code flow with a
//! console-registered redirect URI; that lands when there is a real app to verify it
//! against (see docs/limitations).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::Utc;
use jeeves_tool_api::approval::{ActionGrant, ApprovalRequest};
use jeeves_tool_api::{Tool, ToolCtx, require_str};
use serde_json::{Value, json};

use jeeves_connectors::config::FeishuConfig;
use jeeves_connectors::retry::with_retries;

/// Approval wait.
const APPROVAL_TIMEOUT_SECS: i64 = 120;
/// A message API that takes 20s is down; don't hold the turn hostage.
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);

/// In-process token cache: (token, fetched_at). Public because the tool closure shares it
/// across turns — a token per turn would hammer the auth endpoint for no reason.
#[derive(Default)]
pub struct TokenCache {
    inner: Mutex<Option<(String, Instant)>>,
}

impl TokenCache {
    fn get(&self) -> Option<String> {
        let guard = self
            .inner
            .lock()
            .expect("the token lock should not be poisoned");
        guard
            .as_ref()
            .filter(|(_, at)| at.elapsed() < Duration::from_mins(100))
            .map(|(token, _)| token.clone())
    }

    fn put(&self, token: String) {
        *self
            .inner
            .lock()
            .expect("the token lock should not be poisoned") = Some((token, Instant::now()));
    }
}

pub fn feishu_send_tool(
    config: FeishuConfig,
    planner: jeeves_connectors::reviewed::EffectPlanner,
) -> Tool {
    let cache = Arc::new(TokenCache::default());
    Tool {
        name: "feishu_send".to_string(),
        description: "Send a text message to an allowlisted Feishu chat or member. By default it only writes a draft into the local outbox; actually sending needs live turned on in the config, and every send asks first."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "to": {"type": "string", "description": "recipient id (open_id or chat_id, must be allowlisted)"},
                "text": {"type": "string", "description": "message body (plain text)"},
                "dry_run": {"type": "boolean", "description": "keep a draft, do not send. Unset = follow the config"}
            },
            "required": ["to", "text"]
        }),
        handler: Arc::new(move |ctx: ToolCtx, args: Value| {
            let config = config.clone();
            let cache = cache.clone();
            Box::pin(async move { run(ctx, config, cache, args, planner).await })
        }),
    }
}

async fn run(
    ctx: ToolCtx,
    config: FeishuConfig,
    cache: Arc<TokenCache>,
    args: Value,
    planner: jeeves_connectors::reviewed::EffectPlanner,
) -> Result<String> {
    let to = require_str(&args, "to")?.trim().to_string();
    let text = require_str(&args, "text")?;
    let dry_run = args
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    if !config.permits(&to) {
        bail!(
            "Recipient {to} is not on the allowlist.\n\n             The allowlist is allow_recipients in {} (feishu section) — only a person can change it; empty means nobody is allowed.",
            ctx.home.join("connectors.json").display()
        );
    }

    if dry_run || !config.live {
        let path = write_draft(&ctx.home, &config, &to, &text).await?;
        return Ok(format!(
            "Feishu draft put in the outbox ({}): to {to}.{}",
            path.display(),
            if config.live {
                " this run's dry_run asked for it"
            } else {
                "; the connector is not live, so nothing was sent"
            }
        ));
    }

    use jeeves_connectors::reviewed::EffectStep;
    use jeeves_kernel::strategy::StrategyDecision;
    let preview = send_approval(&config, &ctx.home, &to, &text)?;
    let account = format!(
        "feishu:{}:{}:{}",
        config.base_url,
        config.app_id,
        config.identity().map_err(anyhow::Error::msg)?
    );
    let envelope = json!({"to":to,"text":text,"receiveIdType":config.receive_id_type});
    let action = jeeves_connectors::reviewed::action(&ctx, &account, &envelope).await?;
    let (state, _, saved) = action.graph().await?;
    let checkpoint = saved.as_deref().map(serde_json::from_str).transpose()?;
    let next = |checkpoint, approved| {
        planner(EffectStep {
            home: &ctx.home,
            effect: "feishu_send",
            id: &action.id,
            envelope: &envelope,
            checkpoint,
            approved,
        })
    };
    let (revision, decision) = next(checkpoint.as_ref(), None).await?;
    action.pin(&revision).await?;
    if state == "confirmed" {
        anyhow::ensure!(
            matches!(decision, StrategyDecision::VerifyAndFinish { .. }),
            "Missing terminal Feishu cursor"
        );
        let id = action
            .reference()
            .await?
            .context("Missing confirmed Feishu reference")?;
        return Ok(format!(
            "Feishu previously confirmed {id}. {}",
            record_receipt(&ctx, &id, true).await?
        ));
    }
    let (id, read) = match decision {
        StrategyDecision::AwaitApproval { operation, .. } if state == "queued" => {
            anyhow::ensure!(
                operation.tool == "post_message" && operation.input == envelope,
                "Feishu preview changed"
            );
            let broker = ctx.approval.as_ref().context(
                "Sending a Feishu message requires an approval interface; nothing was sent",
            )?;
            let outcome = broker.request(preview).await;
            if !outcome.approved() {
                action.deny().await?;
                bail!("{}", outcome.refusal("send"));
            }
            let (_, allowed) = next(None, Some(operation.fingerprint())).await?;
            let StrategyDecision::Continue {
                operations,
                checkpoint,
                ..
            } = allowed
            else {
                bail!("Expected Feishu dispatch")
            };
            anyhow::ensure!(
                operations == [operation],
                "Feishu dispatch changed after approval"
            );
            let token = access_token(&config, &ctx.home, &cache).await?;
            anyhow::ensure!(
                action
                    .dispatch_graph(&revision, &serde_json::to_string(&checkpoint)?)
                    .await?,
                "Feishu action already claimed"
            );
            let id = match send_message(&config, &token, &to, &text).await {
                Ok(id) => id,
                Err(error) => {
                    action.settle("unknown").await?;
                    if let Some(sink) = &ctx.on_uncertain {
                        sink("Feishu outcome needs reconciliation");
                    }
                    return Err(error);
                }
            };
            action.record_reference(&id).await?;
            let (_, read) = planner(EffectStep {
                home: &ctx.home,
                effect: "feishu_send",
                id: &action.id,
                envelope: &envelope,
                checkpoint: Some(&checkpoint),
                approved: None,
            })
            .await?;
            (id, read)
        }
        decision if matches!(state.as_str(), "unknown" | "started") => (
            action.reference().await?.context(
                "Feishu outcome unknown; reconcile the original operation before another send",
            )?,
            decision,
        ),
        _ => bail!("Feishu action is {state}"),
    };
    let StrategyDecision::Continue {
        operations,
        checkpoint,
        ..
    } = read
    else {
        bail!("Expected a Feishu readback")
    };
    anyhow::ensure!(
        operations.len() == 1
            && operations[0].tool == "read_message"
            && operations[0].input == envelope,
        "Feishu readback binding differs"
    );
    let token = access_token(&config, &ctx.home, &cache).await?;
    let seen = verify_text(&config, &token, &id, &to, &text).await;
    if !matches!(seen, Ok(true)) {
        let receipt = record_receipt(&ctx, &id, false).await?;
        if let Some(sink) = &ctx.on_uncertain {
            sink("Feishu provider has not confirmed the submitted message");
        }
        bail!("Feishu {id} stays unconfirmed; reconcile the original operation. {receipt}")
    }
    let (_, finish) = planner(EffectStep {
        home: &ctx.home,
        effect: "feishu_send",
        id: &action.id,
        envelope: &envelope,
        checkpoint: Some(&checkpoint),
        approved: None,
    })
    .await?;
    anyhow::ensure!(
        matches!(finish, StrategyDecision::VerifyAndFinish { .. }),
        "Missing terminal Feishu step"
    );
    let confirmed = action
        .confirm_graph(&revision, &serde_json::to_string(&checkpoint)?, &id)
        .await?;
    anyhow::ensure!(
        confirmed || action.confirmation().await?.as_deref() == Some(&id),
        "Feishu action changed during receiver verification"
    );
    Ok(format!(
        "Sent to {to} (Feishu message_id {id}). {}",
        record_receipt(&ctx, &id, true).await?
    ))
}

pub fn send_approval(
    config: &FeishuConfig,
    home: &std::path::Path,
    to: &str,
    text: &str,
) -> Result<ApprovalRequest> {
    required_secret(config, home)?;
    let content_hash = jeeves_state::ledger::digest_of(text.as_bytes());
    let identity = config.identity().map_err(anyhow::Error::msg)?;
    let account = format!("{}:{}:{identity}", config.base_url, config.app_id);
    let destination = format!("{}:{to}", config.receive_id_type);
    Ok(ApprovalRequest {
        tool: "feishu_send".to_string(),
        args_preview: format!(
            "Channel: Feishu\nAccount: {account}\nTo: {destination}\nContent digest: {content_hash}\n\n{text}"
        ),
        reason: "the connector is live; every actual send is confirmed".to_string(),
        timeout_secs: APPROVAL_TIMEOUT_SECS,
        remember: None,
        action: Some(ActionGrant {
            account,
            resource: "feishu".into(),
            action: "send".into(),
            destination,
            content_hash: Some(content_hash),
            scope: "once".into(),
            expires_at: Some(Utc::now().timestamp() + APPROVAL_TIMEOUT_SECS),
        }),
    })
}

fn required_secret(config: &FeishuConfig, home: &std::path::Path) -> Result<String> {
    config.secret(home).with_context(||format!("the Feishu app_secret could not be found ({}) — put it in the keychain or an environment variable first.",config.app_secret))
}

pub async fn access_token(
    config: &FeishuConfig,
    home: &std::path::Path,
    cache: &TokenCache,
) -> Result<String> {
    let secret = required_secret(config, home)?;
    Ok(match config.identity().map_err(anyhow::Error::msg)? {
        "user" => jeeves_connectors::feishu_oauth::access_token(config, home).await?,
        _ => match cache.get() {
            Some(token) => token,
            None => {
                let token = tenant_token(config, &secret).await?;
                cache.put(token.clone());
                token
            }
        },
    })
}

async fn record_receipt(ctx: &ToolCtx, id: &str, seen: bool) -> Result<String> {
    let Some(run) = &ctx.task_run_id else {
        return Ok(format!("Standalone receiver evidence: {id}"));
    };
    let pool = ctx.chat.pool();
    let row = jeeves_state::Runs::new(pool.clone())
        .get(run)
        .await?
        .context("Missing Feishu run")?;
    let receipts = jeeves_state::Receipts::new(pool);
    let receipt = receipts
        .claim(
            &row.task_id,
            Some(run),
            "feishu_message",
            &format!("feishu:{id}"),
        )
        .await?;
    if seen {
        receipts.confirm(receipt, Some(id)).await?;
        Ok(format!("Receipt {receipt} confirmed by read-back."))
    } else {
        Ok(format!("Receipt {receipt} claimed."))
    }
}

async fn fetch_message(config: &FeishuConfig, token: &str, message_id: &str) -> Result<Value> {
    let mut url = reqwest::Url::parse(&config.base_url)?;
    url.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("Invalid Feishu endpoint"))?
        .pop_if_empty()
        .extend(["open-apis", "im", "v1", "messages", message_id]);
    let body: Value = client()?
        .get(url)
        .bearer_auth(token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    anyhow::ensure!(body["code"].as_i64() == Some(0), "Feishu read-back failed");
    Ok(body)
}

/// Verify the immutable remote ID and delivered text, including the conversation for chat targets.
pub async fn verify_text(
    config: &FeishuConfig,
    token: &str,
    id: &str,
    recipient: &str,
    text: &str,
) -> Result<bool> {
    let packet = fetch_message(config, token, id).await?;
    Ok(packet
        .pointer("/data/items")
        .and_then(|i| i.as_array())
        .is_some_and(|items| {
            items.iter().any(|item| {
                item["message_id"] == id
                    && item["msg_type"] == "text"
                    && item["deleted"].as_bool() != Some(true)
                    && (config.receive_id_type != "chat_id" || item["chat_id"] == recipient)
                    && item
                        .pointer("/body/content")
                        .and_then(|v| v.as_str())
                        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
                        .is_some_and(|v| v["text"] == text)
            })
        }))
}

/// The app-identity token. `code != 0` is a real answer from Feishu, quote it verbatim.
async fn tenant_token(config: &FeishuConfig, secret: &str) -> Result<String> {
    let url = format!(
        "{}/open-apis/auth/v3/tenant_access_token/internal",
        config.base_url.trim_end_matches('/')
    );
    let app_id = config.app_id.clone();
    let response = with_retries(|| async {
        client()?
            .post(&url)
            .json(&json!({ "app_id": app_id, "app_secret": secret }))
            .send()
            .await
            .context("could not reach the Feishu auth endpoint")
    })
    .await?;
    let body: Value = response
        .json()
        .await
        .context("the Feishu auth endpoint did not return JSON")?;
    if body.get("code").and_then(Value::as_i64) != Some(0) {
        bail!(
            "Feishu refused to issue a token: {} {} (check app_id / app_secret and the app's availability scope)",
            body.get("code").unwrap_or(&Value::Null),
            body.get("msg").and_then(Value::as_str).unwrap_or("")
        );
    }
    body.get("tenant_access_token")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("the Feishu reply has no tenant_access_token"))
}

pub async fn send_message(
    config: &FeishuConfig,
    token: &str,
    to: &str,
    text: &str,
) -> Result<String> {
    let url = format!(
        "{}/open-apis/im/v1/messages?receive_id_type={}",
        config.base_url.trim_end_matches('/'),
        config.receive_id_type
    );
    let content = json!({ "text": text }).to_string();
    let response = client()?
        .post(url)
        .bearer_auth(token)
        .json(&json!({ "receive_id": to, "msg_type": "text", "content": content }))
        .send()
        .await
        .context("could not reach the Feishu message endpoint")?;
    let body: Value = response
        .error_for_status()?
        .json()
        .await
        .context("the Feishu message endpoint did not return JSON")?;
    if body.get("code").and_then(Value::as_i64) != Some(0) {
        bail!(
            "Feishu refused the send: {} {}",
            body.get("code").unwrap_or(&Value::Null),
            body.get("msg").and_then(Value::as_str).unwrap_or("")
        );
    }
    body.get("data")
        .and_then(|data| data.get("message_id"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .context("Feishu accepted the send without a message ID; review delivery")
}

fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(HTTP_TIMEOUT)
        .user_agent(concat!("jeeves/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("could not build the HTTP client")
}

pub async fn write_draft(
    home: &std::path::Path,
    config: &FeishuConfig,
    to: &str,
    text: &str,
) -> Result<std::path::PathBuf> {
    let dir = home.join("outbox");
    tokio::fs::create_dir_all(&dir).await?;
    let stamp = Utc::now().format("%Y%m%dT%H%M%S");
    let safe_to: String = to
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .take(40)
        .collect();
    let path = dir.join(format!("feishu-{stamp}-{safe_to}.txt"));
    let kind = if config.receive_id_type == "chat_id" {
        "chat_id"
    } else {
        "open_id"
    };
    let text = format!("To: {to} ({kind})\nApp: {}\n\n{text}\n", config.app_id);
    tokio::fs::write(&path, text).await?;
    Ok(path)
}
