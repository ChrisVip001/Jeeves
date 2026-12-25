//! One private Feishu bot. Jeeves dials out, so no public address is needed.
//! Only the linked account can answer, and only through a durable event.
mod bind;
mod card;
mod frame;

use crate::commitments::{Delivery, Ledger, Sent};
use crate::host::auth::{checked_auth, edit_auth};
use crate::workbench::GeneralHost;
use base64::{Engine, engine::general_purpose::STANDARD};
use frame::{Frame, Parts};
use futures_util::{SinkExt, StreamExt};
use reqwest::{StatusCode, Url, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::{client::generate_key, derive_accept_key},
        protocol::Role,
    },
};

pub use bind::{command, read_secret_line};
pub(crate) use card::decision as decision_card;

const BASE: &str = "https://open.feishu.cn";
const SECTION: &str = "feishu";

/// Kept in `auth.json` with the other credentials, never in the account database.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub(crate) struct Link {
    app_id: String,
    app_secret: String,
    /// The only Feishu user who receives messages and may answer them.
    #[serde(default)]
    open_id: String,
}

pub(crate) struct Feishu {
    http: reqwest::Client,
    base: Url,
    link: Link,
    token: tokio::sync::Mutex<Option<(String, Instant)>>,
}

/// What to show on the phone after a tap.
pub(crate) struct Ack {
    pub ok: bool,
    pub text: String,
}

fn offline(error: reqwest::Error) -> String {
    // The URL can hold a connection ticket.
    format!("Feishu is unreachable: {}", error.without_url())
}

fn loopback(url: &Url) -> bool {
    matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
}

fn accepted(body: &Value) -> Result<(), String> {
    match body["code"].as_i64() {
        Some(0) => Ok(()),
        code => Err(format!(
            "Feishu refused the request ({}): {}",
            code.unwrap_or(-1),
            body["msg"].as_str().unwrap_or("no reason given")
        )),
    }
}

impl GeneralHost {
    pub(crate) fn feishu_link(&self) -> Option<Link> {
        let auth = checked_auth(&self.auth_path()).ok()?;
        serde_json::from_value::<Link>(auth[SECTION].clone())
            .ok()
            .filter(|link| !link.open_id.is_empty())
    }

    pub(crate) fn save_feishu(&self, link: Option<&Link>) -> std::io::Result<()> {
        let value = link.map(serde_json::to_value).transpose()?;
        edit_auth(&self.auth_path(), SECTION, |section| {
            section.clear();
            if let Some(Value::Object(fields)) = value {
                section.extend(fields);
            }
        })
    }
}

impl Feishu {
    pub fn new(link: Link) -> Result<Self, String> {
        let base = std::env::var("JEEVES_FEISHU_BASE").unwrap_or_else(|_| BASE.to_owned());
        let base = Url::parse(&base).map_err(|_| "Invalid Feishu address.")?;
        if base.scheme() != "https" && !loopback(&base) {
            return Err("Feishu requires HTTPS.".into());
        }
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(offline)?;
        Ok(Self {
            http,
            base,
            link,
            token: tokio::sync::Mutex::default(),
        })
    }

    async fn post(&self, path: &str, token: Option<&str>, body: &Value) -> Result<Value, String> {
        let url = self.base.join(path).map_err(|e| e.to_string())?;
        let mut request = self
            .http
            .post(url)
            .timeout(Duration::from_secs(15))
            .header("locale", "zh")
            .json(body);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        // Errors are described in the body, whatever the status.
        let response = request.send().await.map_err(offline)?;
        let status = response.status().as_u16();
        let body: Value = response
            .json()
            .await
            .map_err(|_| format!("Feishu returned HTTP {status} without a readable body."))?;
        accepted(&body)?;
        Ok(body)
    }

    async fn token(&self) -> Result<String, String> {
        let mut cached = self.token.lock().await;
        if let Some((token, until)) = &*cached
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        let body = json!({"app_id": self.link.app_id, "app_secret": self.link.app_secret});
        let path = "/open-apis/auth/v3/tenant_access_token/internal";
        let reply = self.post(path, None, &body).await?;
        let token = reply["tenant_access_token"]
            .as_str()
            .ok_or("Feishu returned no access token.")?
            .to_owned();
        let life = reply["expire"].as_u64().unwrap_or(0).saturating_sub(300);
        *cached = Some((token.clone(), Instant::now() + Duration::from_secs(life)));
        Ok(token)
    }

    /// `key` lets Feishu drop a repeat when an earlier reply was lost.
    async fn send(&self, key: &str, card: &Value) -> Result<(), String> {
        let digest = format!(
            "{:x}",
            Sha256::digest(format!("{}\n{key}", self.link.open_id))
        );
        let body = json!({
            "receive_id": self.link.open_id,
            "msg_type": "interactive",
            "content": card.to_string(),
            "uuid": digest[..32],
        });
        let path = "/open-apis/im/v1/messages?receive_id_type=open_id";
        let token = self.token().await?;
        let sent = self.post(path, Some(&token), &body).await;
        if sent.is_err() {
            // A revoked token must not outlive its first failure.
            *self.token.lock().await = None;
        }
        sent.map(drop)
    }

    /// Send every message that is due. `wanted` drops ones that no longer matter.
    pub async fn dispatch<F: Future<Output = bool>>(
        &self,
        ledger: &Ledger,
        now: i64,
        wanted: impl Fn(Value) -> F,
    ) -> std::io::Result<Option<String>> {
        let mut failed = None;
        while let Some(item) = ledger.claim_delivery(now)? {
            let Delivery { key, body, .. } = &item;
            let sent = if !wanted(body.clone()).await {
                Sent::Dropped
            } else {
                match self.send(key, &card::render(body)).await {
                    Ok(()) => Sent::Delivered,
                    Err(error) => Sent::Failed(error),
                }
            };
            ledger.settle_delivery(&item, now, &sent)?;
            if let Sent::Failed(error) = sent {
                failed = Some(error);
            }
        }
        Ok(failed)
    }

    async fn connect(&self) -> Result<(WebSocketStream<reqwest::Upgraded>, u64, Duration), String> {
        let body = json!({"AppID": self.link.app_id, "AppSecret": self.link.app_secret});
        let reply = self.post("/callback/ws/endpoint", None, &body).await?;
        let raw = reply["data"]["URL"].as_str().unwrap_or_default();
        let secure = raw
            .strip_prefix("wss://")
            .map(|rest| format!("https://{rest}"));
        let plain = raw
            .strip_prefix("ws://")
            .map(|rest| format!("http://{rest}"));
        let url = secure
            .or(plain)
            .and_then(|url| Url::parse(&url).ok())
            .filter(|url| url.scheme() == "https" || (loopback(&self.base) && loopback(url)))
            .ok_or("Feishu returned an unusable connection address.")?;
        let service = url
            .query_pairs()
            .find(|(key, _)| key == "service_id")
            .and_then(|(_, value)| value.parse().ok())
            .unwrap_or(0);
        let ping = reply["data"]["ClientConfig"]["PingInterval"].as_u64();
        let key = generate_key();
        let request = self
            .http
            .get(url)
            .version(reqwest::Version::HTTP_11)
            .header(header::UPGRADE, "websocket")
            .header(header::CONNECTION, "Upgrade")
            .header(header::SEC_WEBSOCKET_VERSION, "13")
            .header(header::SEC_WEBSOCKET_KEY, &key);
        let response = tokio::time::timeout(Duration::from_secs(20), request.send())
            .await
            .map_err(|_| "Feishu did not answer the connection.")?
            .map_err(offline)?;
        let accept = derive_accept_key(key.as_bytes());
        if response.status() != StatusCode::SWITCHING_PROTOCOLS
            || response
                .headers()
                .get(header::SEC_WEBSOCKET_ACCEPT)
                .is_none_or(|value| value != accept.as_str())
        {
            let reason = response.headers().get("Handshake-Msg");
            return Err(format!(
                "Feishu refused the connection: {}",
                reason
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("no reason given")
            ));
        }
        let stream = response.upgrade().await.map_err(offline)?;
        let socket = WebSocketStream::from_raw_socket(stream, Role::Client, None).await;
        Ok((socket, service, interval(ping)))
    }

    /// Serve one connection until it drops or `handle` returns `Break`. Every
    /// event is acknowledged only after `handle` has recorded it.
    pub async fn listen<T>(
        &self,
        mut handle: impl FnMut(&Value) -> (Option<Ack>, Option<T>),
    ) -> Result<T, String> {
        const DROPPED: &str = "The Feishu connection closed.";
        let (mut socket, service, mut every) = self.connect().await?;
        let mut parts = Parts::default();
        let mut heard = Instant::now();
        let mut next_ping = tokio::time::Instant::now();
        loop {
            let message = tokio::select! {
                message = socket.next() => message.ok_or(DROPPED)?.map_err(|_| DROPPED)?,
                () = tokio::time::sleep_until(next_ping) => {
                    // A sleeping laptop leaves a dead socket that never errors.
                    if heard.elapsed() > every * 2 + Duration::from_secs(5) {
                        return Err("The Feishu connection stopped responding.".into());
                    }
                    let ping = Message::Binary(Frame::ping(service).encode().into());
                    socket.send(ping).await.map_err(|_| DROPPED)?;
                    next_ping = tokio::time::Instant::now() + every;
                    continue;
                }
            };
            heard = Instant::now();
            let bytes = match message {
                Message::Binary(bytes) => bytes,
                Message::Close(_) => return Err(DROPPED.into()),
                _ => continue,
            };
            let Some(mut frame) = Frame::decode(&bytes) else {
                continue;
            };
            if frame.method == 0 {
                if frame.header("type") == "pong"
                    && let Ok(config) = serde_json::from_slice::<Value>(&frame.payload)
                    && let Some(seconds) = config["PingInterval"].as_u64()
                {
                    every = interval(Some(seconds));
                }
                continue;
            }
            let Some(payload) = parts.join(&frame, Instant::now()) else {
                continue;
            };
            let event = serde_json::from_slice(&payload).unwrap_or(Value::Null);
            let (ack, done) = handle(&event);
            let mut reply = json!({"code": 200, "headers": null, "data": null});
            if let Some(ack) = ack {
                let kind = if ack.ok { "success" } else { "error" };
                let toast = json!({"toast": {"type": kind, "content": ack.text}});
                reply["data"] = json!(STANDARD.encode(toast.to_string()));
            }
            frame.payload = reply.to_string().into_bytes();
            frame.headers.push(("biz_rt".into(), "0".into()));
            let reply = Message::Binary(frame.encode().into());
            socket.send(reply).await.map_err(|_| DROPPED)?;
            if let Some(done) = done {
                let _ = socket.close(None).await;
                return Ok(done);
            }
        }
    }

    /// The owner's reply on a card, or None for anyone else and other events.
    pub fn answer(&self, event: &Value) -> Option<card::Answer> {
        let sender = event["event"]["operator"]["open_id"].as_str()?;
        (event["header"]["event_type"] == "card.action.trigger" && sender == self.link.open_id)
            .then(|| card::answer(&event["event"]["action"]))?
    }
}

fn interval(seconds: Option<u64>) -> Duration {
    Duration::from_secs(seconds.unwrap_or(120).clamp(5, 600))
}
