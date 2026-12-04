//! Email connector: IMAP reads use BODY.PEEK (never mark a human's mail read); SMTP sends are
//! drafts by default, allowlisted, and every live recipient gets its own scoped approval.

use anyhow::{Context, Result, bail, ensure};
use async_imap::Client;
use chrono::Utc;
use jeeves_connectors::reviewed::{EffectPlanner, EffectStep};
use jeeves_kernel::strategy::StrategyDecision;
use jeeves_state::{GrantRequest, Grants};
use jeeves_tool_api::approval::{ActionGrant, ApprovalRequest};
use jeeves_tool_api::{Tool, ToolCtx, require_str};
use lettre::message::Mailbox;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde_json::{Value, json};
use std::fmt::Debug;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};

use jeeves_connectors::config::{EmailConfig, MailSecurity};

const APPROVAL_TIMEOUT_SECS: i64 = 120;
const MAX_BODY_CHARS: usize = 16_000;

trait MailStream: AsyncRead + AsyncWrite + Unpin + Debug + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Debug + Send> MailStream for T {}
type BoxStream = Box<dyn MailStream>;

pub fn email_read_tool(config: EmailConfig) -> Tool {
    Tool {
        name: "email_read".into(),
        description: "Read recent UNSEEN mail headers and plain-text bodies over IMAP. Uses BODY.PEEK, so messages stay unread. Read-only.".into(),
        input_schema: json!({
            "type":"object",
            "properties":{
                "mailbox":{"type":"string","description":"mailbox name; defaults to INBOX"},
                "limit":{"type":"integer","minimum":1,"maximum":50}
            },
            "additionalProperties":false
        }),
        handler: Arc::new(move |ctx, args| {
            let config = config.clone();
            Box::pin(async move { read(ctx, config, args).await })
        }),
    }
}

pub fn email_send_tool(config: EmailConfig, planner: EffectPlanner) -> Tool {
    Tool {
        name: "email_send".into(),
        description: "Draft or send an email. Draft mode is the default; live sends require allowlisting and a scoped human approval per recipient and exact content.".into(),
        input_schema: json!({
            "type":"object",
            "properties":{
                "to":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":20},
                "subject":{"type":"string"},
                "body":{"type":"string"},
                "dry_run":{"type":"boolean","description":"write a draft even when live is on; unset follows the config"}
            },
            "required":["to","subject","body"],
            "additionalProperties":false
        }),
        handler: Arc::new(move |ctx, args| {
            let config = config.clone();
            Box::pin(async move { send(ctx, config, args, planner).await })
        }),
    }
}

async fn read(ctx: ToolCtx, config: EmailConfig, args: Value) -> Result<String> {
    let mailbox = args
        .get("mailbox")
        .and_then(Value::as_str)
        .unwrap_or("INBOX")
        .to_string();
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(10)
        .min(50) as usize;
    let secret = config.bearer(&ctx.home).await?;
    let mut session = imap_session(&config, &secret).await?;
    session
        .select(&mailbox)
        .await
        .context("IMAP SELECT failed")?;
    let found = session
        .uid_search("UNSEEN")
        .await
        .context("IMAP UID SEARCH failed")?;
    let mut uids: Vec<u32> = found.into_iter().collect();
    uids.sort_unstable_by(|a, b| b.cmp(a));
    uids.truncate(limit);
    if uids.is_empty() {
        let _ = session.logout().await;
        return Ok(json!({"mailbox":mailbox,"messages":[],"count":0}).to_string());
    }
    let set = uids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let mut fetches = session
        .uid_fetch(set, "BODY.PEEK[]")
        .await
        .context("IMAP UID FETCH failed")?;
    let mut messages = Vec::new();
    use futures_util::TryStreamExt;
    while let Some(message) = fetches.try_next().await? {
        let uid = message.uid.unwrap_or_default();
        let Some(raw) = message.body() else { continue };
        let parsed = match mailparse::parse_mail(raw) {
            Ok(parsed) => parsed,
            Err(error) => {
                messages.push(json!({"uid":uid,"error":format!("could not parse MIME: {error}")}));
                continue;
            }
        };
        use mailparse::MailHeaderMap;
        let subject = parsed
            .headers
            .get_first_value("Subject")
            .unwrap_or_else(|| "(no subject)".into());
        let from = parsed
            .headers
            .get_first_value("From")
            .unwrap_or_else(|| "(unknown sender)".into());
        let date = parsed.headers.get_first_value("Date");
        let body = parsed.get_body().unwrap_or_default();
        let body = cap_chars(body, MAX_BODY_CHARS);
        messages.push(json!({"uid":uid,"from":from,"subject":subject,"date":date,"body":body}));
    }
    drop(fetches);
    let _ = session.logout().await;
    Ok(serde_json::to_string_pretty(
        &json!({"mailbox":mailbox,"messages":messages,"count":messages.len()}),
    )?)
}

fn cap_chars(text: String, max: usize) -> String {
    if text.chars().count() <= max {
        text
    } else {
        let mut capped: String = text.chars().take(max).collect();
        capped.push_str("\n[truncated]");
        capped
    }
}

async fn send(
    ctx: ToolCtx,
    config: EmailConfig,
    args: Value,
    planner: EffectPlanner,
) -> Result<String> {
    let recipients = parse_recipients(&args)?;
    let subject = require_str(&args, "subject")?;
    let body = require_str(&args, "body")?;
    let dry_run = args
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    for recipient in &recipients {
        if !config.permits(recipient.email.as_ref()) {
            bail!(
                "Recipient {recipient} is not on the email allowlist; only a person can edit allow_recipients in connectors.json"
            );
        }
    }
    if dry_run || !config.live {
        let path = write_draft(&ctx.home, &config, &recipients, &subject, &body).await?;
        return Ok(format!(
            "Email draft written to {} for {} recipient(s); nothing was sent{}.",
            path.display(),
            recipients.len(),
            if config.live {
                " because dry_run was set"
            } else {
                ""
            }
        ));
    }

    let secret = config.bearer(&ctx.home).await?;
    let frozen = json!({"from":config.from,"to":recipients.iter().map(ToString::to_string).collect::<Vec<_>>(),"subject":subject,"body":body});
    let action =
        jeeves_connectors::reviewed::action(&ctx, &format!("email:{}", config.username), &frozen)
            .await?;
    let message_id = format!("<{}@jeeves.local>", action.id);
    let (state, _, stored) = action.graph().await?;
    let checkpoint = stored.as_deref().map(serde_json::from_str).transpose()?;
    let (revision, decision) = planner(EffectStep {
        home: &ctx.home,
        effect: "email_send",
        id: &action.id,
        envelope: &frozen,
        checkpoint: checkpoint.as_ref(),
        approved: None,
    })
    .await?;
    action.pin(&revision).await?;
    let submission = Submission {
        ctx: &ctx,
        config: &config,
        secret: &secret,
        action: &action,
        revision: &revision,
        message_id: &message_id,
        envelope: &frozen,
        planner,
    };
    if matches!(state.as_str(), "started" | "unknown" | "confirmed") {
        if state == "confirmed" {
            ensure!(
                matches!(decision, StrategyDecision::VerifyAndFinish { .. }),
                "Invalid settled mail checkpoint"
            );
            let evidence = action
                .confirmation()
                .await?
                .context("Missing provider evidence")?;
            let receipt = record_receipt(&ctx, &message_id, true, Some(&evidence)).await;
            return Ok(format!(
                "Mail provider previously confirmed {message_id}. {receipt}"
            ));
        }
        return submission.confirm(decision).await;
    }
    ensure!(state == "queued", "Email action {} is {state}", action.id);
    let StrategyDecision::AwaitApproval { operation, .. } = decision else {
        bail!("Mail graph requires an approval")
    };
    ensure!(
        operation.tool == "smtp_submit" && operation.input == frozen,
        "Invalid mail preview"
    );
    let from: Mailbox = config
        .from
        .parse()
        .context("email.from is not a valid mailbox")?;
    let mut builder = Message::builder()
        .from(from)
        .subject(&subject)
        .message_id(Some(message_id.clone()));
    for recipient in &recipients {
        builder = builder.to(recipient.clone());
    }
    let message = builder
        .body(body.clone())
        .context("could not build the email")?;
    let mailer = smtp_transport(&config, &secret)?;
    match approve(&ctx, &config, &recipients, &subject, &body).await {
        Ok(_) => (),
        Err(error) => {
            action.deny().await?;
            return Err(error);
        }
    };
    let (_, next) = planner(EffectStep {
        home: &ctx.home,
        effect: "email_send",
        id: &action.id,
        envelope: &frozen,
        checkpoint: None,
        approved: Some(operation.fingerprint()),
    })
    .await?;
    let StrategyDecision::Continue {
        operations,
        checkpoint,
        ..
    } = next
    else {
        bail!("Mail graph did not authorize dispatch")
    };
    ensure!(
        operations == [operation],
        "Mail dispatch changed after approval"
    );
    if !action
        .dispatch_graph(&revision, &serde_json::to_string(&checkpoint)?)
        .await?
    {
        bail!(
            "Email action {} is {}; nothing was sent",
            action.id,
            action.state().await?
        )
    }
    match mailer.send(message).await {
        Ok(_) => {
            let (_, next) = planner(EffectStep {
                home: &ctx.home,
                effect: "email_send",
                id: &action.id,
                envelope: &frozen,
                checkpoint: Some(&checkpoint),
                approved: None,
            })
            .await?;
            submission.confirm(next).await
        }
        Err(error) => {
            if let Some(code) = error.status() {
                action.settle("rejected").await?;
                let evidence = format!("smtp:{code}");
                let receipt = record_receipt(&ctx, &message_id, false, Some(&evidence)).await;
                bail!("SMTP rejected the message ({code}): {error}. {receipt}");
            }
            if let Some(sink) = &ctx.on_uncertain {
                sink(&format!(
                    "email send {message_id} has an uncertain SMTP outcome: {error}"
                ));
            }
            action.settle("unknown").await?;
            record_claimed(&ctx, &message_id).await;
            bail!(
                "SMTP outcome is unknown after the send started; action {} was not retried: {error}",
                action.id
            );
        }
    }
}

struct Submission<'a> {
    ctx: &'a ToolCtx,
    config: &'a EmailConfig,
    secret: &'a str,
    action: &'a jeeves_state::external_actions::ExternalAction,
    revision: &'a str,
    message_id: &'a str,
    envelope: &'a Value,
    planner: EffectPlanner,
}

impl Submission<'_> {
    async fn confirm(&self, decision: StrategyDecision) -> Result<String> {
        let StrategyDecision::Continue {
            operations,
            checkpoint,
            ..
        } = decision
        else {
            bail!("Mail graph expected readback")
        };
        let [read] = operations.as_slice() else {
            bail!("Expected one readback action")
        };
        ensure!(
            read.tool == "read_sent_copy" && read.input == *self.envelope,
            "Mail graph changed the readback"
        );
        let proof = match tokio::time::timeout(
            Duration::from_secs(30),
            provider_copy(self.config, self.secret, self.message_id, self.envelope),
        )
        .await
        {
            Ok(Ok(proof)) => proof,
            outcome => {
                let reason = match outcome {
                    Ok(Err(error)) => error.to_string(),
                    _ => "IMAP readback timed out".into(),
                };
                if let Some(sink) = &self.ctx.on_uncertain {
                    sink(&reason);
                }
                record_claimed(self.ctx, self.message_id).await;
                bail!(
                    "Mail action {} requires receiver reconciliation: {reason}",
                    self.action.id
                )
            }
        };
        let (_, next) = (self.planner)(EffectStep {
            home: &self.ctx.home,
            effect: "email_send",
            id: &self.action.id,
            envelope: self.envelope,
            checkpoint: Some(&checkpoint),
            approved: None,
        })
        .await?;
        ensure!(
            matches!(next, StrategyDecision::VerifyAndFinish { .. }),
            "Mail graph is missing its finish node"
        );
        ensure!(
            self.action
                .confirm_graph(self.revision, &serde_json::to_string(&checkpoint)?, &proof)
                .await?,
            "Mail action already settled"
        );
        let receipt = record_receipt(self.ctx, self.message_id, true, Some(&proof)).await;
        Ok(format!(
            "Provider confirmed the submitted email {}. {receipt}",
            self.message_id
        ))
    }
}

fn verify_sent_message(raw: &[u8], id: &str, envelope: &Value) -> Result<()> {
    use lettre::message::Mailboxes;
    use mailparse::MailHeaderMap;
    let parsed = mailparse::parse_mail(raw)?;
    let header = |name| {
        parsed
            .headers
            .get_first_value(name)
            .context("Missing sent message header")
    };
    ensure!(
        header("Message-ID")?.trim() == id
            && header("Subject")? == envelope["subject"].as_str().context("Missing subject")?,
        "Sent copy identity or subject differs"
    );
    let from: Mailbox = header("From")?.parse()?;
    let expected: Mailbox = envelope["from"]
        .as_str()
        .context("Missing sender")?
        .parse()?;
    ensure!(from.email == expected.email, "Sent copy sender differs");
    let to: Mailboxes = header("To")?.parse()?;
    let actual: Vec<_> = to.into_iter().map(|m| m.email).collect();
    let expected = parse_recipients(envelope)?
        .into_iter()
        .map(|m| m.email)
        .collect::<Vec<_>>();
    ensure!(actual == expected, "Sent copy recipients differ");
    let body = parsed.get_body()?.replace("\r\n", "\n");
    let expected = envelope["body"]
        .as_str()
        .context("Missing body")?
        .replace("\r\n", "\n");
    ensure!(
        body == expected || body.strip_suffix('\n') == Some(expected.as_str()),
        "Sent copy body differs"
    );
    Ok(())
}

async fn provider_copy(
    config: &EmailConfig,
    secret: &str,
    id: &str,
    envelope: &Value,
) -> Result<String> {
    use async_imap::types::NameAttribute;
    use futures_util::TryStreamExt;
    let mut session = imap_session(config, secret).await?;
    let mut entries = session.list(Some(""), Some("*")).await?;
    let mut sent = None;
    while let Some(entry) = entries.try_next().await? {
        if entry.attributes().contains(&NameAttribute::Sent) {
            ensure!(sent.is_none(), "Ambiguous sent mailbox");
            sent = Some(entry.name().to_owned());
        }
    }
    drop(entries);
    let mailbox = sent.unwrap_or_else(|| "Sent".into());
    let selected = session.examine(&mailbox).await?;
    let uids = session
        .uid_search(format!("HEADER Message-ID \"{id}\""))
        .await?;
    ensure!(uids.len() == 1, "Expected one provider copy of {id}");
    let uid = uids.into_iter().next().context("Missing sent copy")?;
    let mut responses = session.uid_fetch(uid.to_string(), "BODY.PEEK[]").await?;
    let item = responses
        .try_next()
        .await?
        .context("Missing fetched provider copy")?;
    ensure!(item.uid == Some(uid), "Provider returned a different UID");
    verify_sent_message(
        item.body().context("Missing message content")?,
        id,
        envelope,
    )?;
    drop(responses);
    let _ = session.logout().await;
    Ok(format!(
        "imap:{mailbox}:{}:{uid}:{id}",
        selected.uid_validity.context("Missing UID validity")?
    ))
}

async fn approve(
    ctx: &ToolCtx,
    config: &EmailConfig,
    recipients: &[Mailbox],
    subject: &str,
    body: &str,
) -> Result<Vec<String>> {
    let content_hash = jeeves_state::ledger::digest_of(format!("{subject}\0{body}").as_bytes());
    let now = Utc::now().timestamp();
    let grants = Grants::new(ctx.chat.pool());
    let mut approved = Vec::new();
    for recipient in recipients {
        let destination = recipient.email.to_string().to_ascii_lowercase();
        let proof = ActionGrant {
            account: config.username.clone(),
            resource: "email".into(),
            action: "send".into(),
            destination: destination.clone(),
            content_hash: Some(content_hash.clone()),
            scope: "once".into(),
            expires_at: Some(now + APPROVAL_TIMEOUT_SECS),
        };
        let request = GrantRequest {
            account: &proof.account,
            resource: &proof.resource,
            action: &proof.action,
            destination: &proof.destination,
            content_hash: proof.content_hash.as_deref(),
            now,
        };
        if ctx.task_run_id.is_none() && grants.consume(&request).await?.is_some() {
            eprintln!("(jeeves) email send to {destination} used an existing action grant");
            approved.push(destination);
            continue;
        }
        let Some(broker) = ctx.approval.clone() else {
            bail!("Sending email for real needs a human approval channel; nothing was sent");
        };
        let preview = format!(
            "Account {}\nTo {destination}\nSubject: {subject}\nContent digest: {content_hash}\nExpires: {}\nGrant revision: 0\n\n{}",
            config.username,
            proof.expires_at.unwrap_or_default(),
            body
        );
        let outcome = broker
            .request(ApprovalRequest {
                tool: "email_send".into(),
                args_preview: preview,
                reason: "live email send: this recipient, subject and body are authorized together"
                    .into(),
                timeout_secs: APPROVAL_TIMEOUT_SECS,
                remember: None,
                action: Some(proof),
            })
            .await;
        if !outcome.approved() {
            bail!(
                "{} No message was sent to {destination}.",
                outcome.refusal("email send")
            );
        }
        approved.push(destination);
    }

    Ok(approved)
}

fn parse_recipients(args: &Value) -> Result<Vec<Mailbox>> {
    let values = args
        .get("to")
        .and_then(Value::as_array)
        .context("Missing parameter 'to'")?;
    if values.is_empty() || values.len() > 20 {
        bail!("Parameter 'to' must contain between 1 and 20 recipients");
    }
    values
        .iter()
        .map(|value| {
            let raw = value.as_str().context("each recipient must be a string")?;
            raw.parse::<Mailbox>()
                .with_context(|| format!("invalid recipient {raw:?}"))
        })
        .collect()
}

async fn write_draft(
    home: &std::path::Path,
    config: &EmailConfig,
    recipients: &[Mailbox],
    subject: &str,
    body: &str,
) -> Result<std::path::PathBuf> {
    let dir = home.join("outbox");
    tokio::fs::create_dir_all(&dir).await?;
    let path = dir.join(format!(
        "email-{}.json",
        Utc::now().format("%Y%m%dT%H%M%S%.3f")
    ));
    let draft = json!({
        "from":config.from,
        "to":recipients.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "subject":subject,
        "body":body,
        "live":config.live,
    });
    tokio::fs::write(&path, serde_json::to_vec_pretty(&draft)?).await?;
    Ok(path)
}

async fn record_claimed(ctx: &ToolCtx, message_id: &str) {
    let Some((receipts, task_id, run_id)) = receipt_target(ctx).await else {
        return;
    };
    if let Err(error) = receipts
        .claim(
            &task_id,
            Some(&run_id),
            "email_message",
            &format!("email:{message_id}"),
        )
        .await
    {
        eprintln!("(jeeves) the email receipt could not be claimed: {error}");
    }
}

async fn record_receipt(
    ctx: &ToolCtx,
    message_id: &str,
    confirmed: bool,
    evidence: Option<&str>,
) -> String {
    let Some((receipts, task_id, run_id)) = receipt_target(ctx).await else {
        return if ctx.task_run_id.is_none() {
            "Standalone SMTP outcome recorded."
        } else {
            "SMTP action recorded; task receipt unavailable."
        }
        .into();
    };
    match receipts
        .claim(
            &task_id,
            Some(&run_id),
            "email_message",
            &format!("email:{message_id}"),
        )
        .await
    {
        Ok(id) => {
            let settled = if confirmed {
                receipts.confirm(id, evidence).await
            } else {
                receipts.fail(id, evidence).await
            };
            match settled {
                Ok(()) if confirmed => format!("Receipt {id} confirmed by SMTP acceptance."),
                Ok(()) => format!("Receipt {id} recorded as failed."),
                Err(error) => {
                    eprintln!("(jeeves) the email receipt {id} could not be settled: {error}");
                    format!("Receipt {id} could not be settled: {error}.")
                }
            }
        }
        Err(error) => {
            eprintln!("(jeeves) the email receipt could not be claimed: {error}");
            format!("No receipt: {error}")
        }
    }
}

async fn receipt_target(ctx: &ToolCtx) -> Option<(jeeves_state::Receipts, String, String)> {
    let run_id = ctx.task_run_id.as_deref()?;
    let run = jeeves_state::Runs::new(ctx.chat.pool())
        .get(run_id)
        .await
        .ok()??;
    Some((
        jeeves_state::Receipts::new(ctx.chat.pool()),
        run.task_id,
        run_id.to_string(),
    ))
}

fn smtp_transport(
    config: &EmailConfig,
    secret: &str,
) -> Result<AsyncSmtpTransport<Tokio1Executor>> {
    let builder = match config.smtp.security {
        MailSecurity::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(&config.smtp.host)?,
        MailSecurity::Starttls => {
            AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&config.smtp.host)?
        }
        MailSecurity::Plain => {
            AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&config.smtp.host)
        }
    };
    Ok(builder
        .port(config.smtp.port)
        .credentials(lettre::transport::smtp::authentication::Credentials::new(
            config.username.clone(),
            secret.to_string(),
        ))
        .authentication(vec![
            lettre::transport::smtp::authentication::Mechanism::Xoauth2,
        ])
        .timeout(Some(Duration::from_secs(30)))
        .build())
}

async fn imap_session(
    config: &EmailConfig,
    secret: &str,
) -> Result<async_imap::Session<BoxStream>> {
    let host = config.imap.host.as_str();
    let tcp = tokio::net::TcpStream::connect((host, config.imap.port))
        .await
        .with_context(|| format!("could not connect to IMAP {host}:{}", config.imap.port))?;
    let client = match config.imap.security {
        MailSecurity::Tls => {
            let tls = tls_connect(host, tcp).await?;
            let mut client = Client::new(Box::new(tls) as BoxStream);
            read_greeting(&mut client).await?;
            client
        }
        MailSecurity::Starttls => {
            let mut client = Client::new(tcp);
            read_greeting(&mut client).await?;
            client
                .run_command_and_check_ok("STARTTLS", None)
                .await
                .context("IMAP STARTTLS was refused")?;
            let tcp = client.into_inner();
            let tls = tls_connect(host, tcp).await?;
            Client::new(Box::new(tls) as BoxStream)
        }
        MailSecurity::Plain => {
            let mut client = Client::new(Box::new(tcp) as BoxStream);
            read_greeting(&mut client).await?;
            client
        }
    };
    let auth = XOAuth2 {
        user: config.username.clone(),
        token: secret.to_string(),
    };
    client
        .authenticate("XOAUTH2", auth)
        .await
        .map_err(|(error, _)| anyhow::anyhow!("IMAP sign-in failed: {error}"))
}

struct XOAuth2 {
    user: String,
    token: String,
}

impl async_imap::Authenticator for XOAuth2 {
    type Response = String;
    fn process(&mut self, _challenge: &[u8]) -> Self::Response {
        format!("user={}\x01auth=Bearer {}\x01\x01", self.user, self.token)
    }
}

/// Metadata-only inbox polling for human-declared external waits. No body fetch or flag change.
#[derive(Debug)]
pub struct InboxCursor {
    pub uid_validity: u32,
    pub next_uid: u32,
    pub unread_uid: Option<u32>,
}

pub async fn poll_inbox(
    home: &std::path::Path,
    config: &EmailConfig,
    baseline: Option<(u32, u32)>,
) -> Result<InboxCursor> {
    let secret = config.bearer(home).await?;
    tokio::time::timeout(Duration::from_secs(25), async {
        let mut session = imap_session(config, &secret).await?;
        let folder = session
            .examine("INBOX")
            .await
            .context("IMAP EXAMINE failed")?;
        let uid_validity = folder
            .uid_validity
            .context("IMAP server did not supply UIDVALIDITY")?;
        let next_uid = folder
            .uid_next
            .filter(|v| *v > 0)
            .context("IMAP server did not supply UIDNEXT")?;
        let unread_uid = if let Some((validity, first_uid)) = baseline {
            anyhow::ensure!(
                validity == uid_validity && next_uid >= first_uid,
                "mailbox generation changed; review waiting task"
            );
            session
                .uid_search(format!("UNSEEN UID {first_uid}:*"))
                .await
                .context("IMAP UID SEARCH failed")?
                .into_iter()
                .filter(|uid| *uid >= first_uid)
                .min()
        } else {
            None
        };
        let _ = session.logout().await;
        Ok(InboxCursor {
            uid_validity,
            next_uid,
            unread_uid,
        })
    })
    .await
    .context("IMAP inbox poll timed out")?
}

async fn read_greeting<T: AsyncRead + AsyncWrite + Unpin + Debug>(
    client: &mut Client<T>,
) -> Result<()> {
    client
        .read_response()
        .await?
        .context("IMAP server closed before its greeting")?;
    Ok(())
}

async fn tls_connect(
    host: &str,
    tcp: tokio::net::TcpStream,
) -> Result<tokio_rustls::client::TlsStream<tokio::net::TcpStream>> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .context("IMAP TLS protocol configuration failed")?
    .with_root_certificates(roots)
    .with_no_client_auth();
    let server_name = rustls::pki_types::ServerName::try_from(host.to_string())
        .context("invalid IMAP TLS server name")?;
    tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(server_name, tcp)
        .await
        .context("IMAP TLS handshake failed")
}

#[cfg(test)]
#[path = "email_tests.rs"]
mod tests;
