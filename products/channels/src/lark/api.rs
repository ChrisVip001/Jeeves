//! Lark (Feishu) HTTP API client: handshake, tenant_access_token, bot info and message posting.
use anyhow::{Result, bail};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub const DEFAULT_PING_MS: u64 = 120_000;
pub const MIN_PING_MS: u64 = 10_000;

#[derive(Clone)]
pub struct TokenCache {
    value: String,
    until: Instant,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LarkMention {
    pub key: Option<String>,
    pub id: Option<LarkMentionId>,
    pub name: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LarkMentionId {
    pub open_id: Option<String>,
}

pub struct LarkHttp {
    http: Client,
    app_id: String,
    app_secret: String,
    api_base: String,
    ws_base: String,
    token: Mutex<Option<TokenCache>>,
    self_id: Mutex<Option<Option<String>>>,
}

impl LarkHttp {
    pub fn new(app_id: String, app_secret: String, lark_domain: bool) -> Self {
        let (api_base, ws_base) = if lark_domain {
            (
                "https://open.larksuite.com/open-apis".to_string(),
                "https://open.larksuite.com".to_string(),
            )
        } else {
            (
                "https://open.feishu.cn/open-apis".to_string(),
                "https://open.feishu.cn".to_string(),
            )
        };
        Self::with_bases(app_id, app_secret, api_base, ws_base)
    }

    pub fn with_bases(
        app_id: String,
        app_secret: String,
        api_base: String,
        ws_base: String,
    ) -> Self {
        Self {
            http: Client::new(),
            app_id,
            app_secret,
            api_base: api_base.trim_end_matches('/').to_string(),
            ws_base: ws_base.trim_end_matches('/').to_string(),
            token: Mutex::new(None),
            self_id: Mutex::new(None),
        }
    }

    pub async fn handshake(&self) -> Result<(String, i32, u64)> {
        let resp = self
            .http
            .post(format!("{}/callback/ws/endpoint", self.ws_base))
            .header("content-type", "application/json")
            .header("locale", "zh")
            .json(&json!({ "AppID": self.app_id, "AppSecret": self.app_secret }))
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            bail!("could not exchange the connection address: HTTP {status} {text}");
        }
        let body: Value = resp.json().await?;
        let code = body.get("code").and_then(Value::as_i64).unwrap_or(-1);
        let msg = body.get("msg").and_then(Value::as_str).unwrap_or("");
        let data = body.get("data");
        let url = data
            .and_then(|d| d.get("URL"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if code != 0 || url.is_empty() {
            bail!(
                "the connection address was refused: code={code} {msg} — most likely the AppID/AppSecret is wrong, or the app has no long connection enabled"
            );
        }
        let ping_sec = data
            .and_then(|d| d.get("ClientConfig"))
            .and_then(|c| c.get("PingInterval"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let ping_ms = if ping_sec * 1000 >= MIN_PING_MS {
            ping_sec * 1000
        } else {
            DEFAULT_PING_MS
        };
        let service = service_id_of(&url);
        Ok((url, service, ping_ms))
    }

    pub async fn access_token(&self) -> Result<String> {
        {
            let guard = self.token.lock().await;
            if let Some(cache) = guard.as_ref()
                && Instant::now() < cache.until
            {
                return Ok(cache.value.clone());
            }
        }
        let resp = self
            .http
            .post(format!(
                "{}/auth/v3/tenant_access_token/internal",
                self.api_base
            ))
            .json(&json!({ "app_id": self.app_id, "app_secret": self.app_secret }))
            .send()
            .await?;
        let body: Value = resp.json().await?;
        let code = body.get("code").and_then(Value::as_i64).unwrap_or(-1);
        let msg = body.get("msg").and_then(Value::as_str).unwrap_or("");
        let value = body
            .get("tenant_access_token")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if code != 0 || value.is_empty() {
            bail!("could not get a tenant_access_token: code={code} {msg}");
        }
        let expire = body.get("expire").and_then(Value::as_u64).unwrap_or(7200);
        let life_ms = (expire * 1000).saturating_sub(120_000).max(60_000);
        *self.token.lock().await = Some(TokenCache {
            value: value.clone(),
            until: Instant::now() + Duration::from_millis(life_ms),
        });
        Ok(value)
    }

    pub async fn bot_open_id(&self, on_log: &(dyn Fn(&str) + Send + Sync)) -> Option<String> {
        {
            let guard = self.self_id.lock().await;
            if let Some(cached) = guard.as_ref() {
                return cached.clone();
            }
        }
        let fetched: Option<String> = async {
            let token = match self.access_token().await {
                Ok(t) => t,
                Err(error) => {
                    on_log(&format!("asking for the bot's own info failed: {error}"));
                    return None;
                }
            };
            let resp = match self
                .http
                .get(format!("{}/bot/v3/info", self.api_base))
                .bearer_auth(&token)
                .send()
                .await
            {
                Ok(r) => r,
                Err(error) => {
                    on_log(&format!("asking for the bot's own info failed: {error}"));
                    return None;
                }
            };
            let body: Value = match resp.json().await {
                Ok(b) => b,
                Err(error) => {
                    on_log(&format!("asking for the bot's own info failed: {error}"));
                    return None;
                }
            };
            let code = body.get("code").and_then(Value::as_i64).unwrap_or(-1);
            if code != 0 {
                let msg = body.get("msg").and_then(Value::as_str).unwrap_or("");
                on_log(&format!(
                    "asking for the bot's own info was refused: code={code} {msg} — most likely the app has no bot capability enabled, or was never released"
                ));
                return None;
            }
            let open_id = body
                .get("bot")
                .and_then(|b| b.get("open_id"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if open_id.is_none() {
                on_log("the bot info carries no open_id, so it cannot be asked");
            }
            open_id
        }
        .await;
        *self.self_id.lock().await = Some(fetched.clone());
        fetched
    }

    pub async fn post(
        &self,
        chat_id: &str,
        kind: &str,
        content: &Value,
        reply_to: Option<&str>,
    ) -> Result<Option<String>> {
        for attempt in 0..2 {
            let token = self.access_token().await?;
            let (url, body) = match reply_to {
                None => (
                    format!("{}/im/v1/messages?receive_id_type=chat_id", self.api_base),
                    json!({
                        "receive_id": chat_id,
                        "msg_type": kind,
                        "content": serde_json::to_string(content)?,
                    }),
                ),
                Some(msg_id) => (
                    format!("{}/im/v1/messages/{}/reply", self.api_base, msg_id),
                    json!({
                        "msg_type": kind,
                        "content": serde_json::to_string(content)?,
                    }),
                ),
            };
            let resp = self
                .http
                .post(&url)
                .header("content-type", "application/json; charset=utf-8")
                .bearer_auth(&token)
                .json(&body)
                .send()
                .await?;
            let ok = resp.status().is_success();
            let parsed: Value = resp.json().await?;
            let code = parsed.get("code").and_then(Value::as_i64).unwrap_or(-1);
            if ok && code == 0 {
                return Ok(parsed
                    .get("data")
                    .and_then(|d| d.get("message_id"))
                    .and_then(Value::as_str)
                    .map(str::to_string));
            }
            if (code == 99_991_663 || code == 99_991_661) && attempt == 0 {
                *self.token.lock().await = None;
                continue;
            }
            let msg = parsed.get("msg").and_then(Value::as_str).unwrap_or("");
            bail!("sending the message failed: code={code} {msg}");
        }
        unreachable!()
    }
}

pub fn service_id_of(url: &str) -> i32 {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return 0;
    };
    parsed
        .query_pairs()
        .find(|(k, _)| k == "service_id")
        .and_then(|(_, v)| v.parse::<i32>().ok())
        .unwrap_or(0)
}
