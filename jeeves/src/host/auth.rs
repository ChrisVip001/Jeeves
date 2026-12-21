//! Self-developed sign-in flows for General: ChatGPT browser OAuth (PKCE),
//! GitHub Copilot device authorization and Google Vertex ADC. Tokens are stored
//! only in `$JEEVES_HOME/general/auth.json` (0600), never in logs or transcripts.
use crate::codec::{percent_decode, percent_encode};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use reqwest::Client;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const DEFAULT_AUTH_BASE: &str = "https://auth.openai.com";
const DEFAULT_RESOURCE: &str = "https://api.openai.com/v1";
const DEFAULT_GITHUB_BASE: &str = "https://github.com";
const DEFAULT_GITHUB_API_BASE: &str = "https://api.github.com";
const DEFAULT_COPILOT_BASE: &str = "https://api.githubcopilot.com";
const DEFAULT_COPILOT_CLIENT_ID: &str = "01ab8ac9400c4e429b23";
const DYNAMIC_CLIENT_ID: &str = "dynamic_agent_client";
const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
const REFRESH_MARGIN: f64 = 300.0;

fn now_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |duration| duration.as_secs_f64())
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

fn valid_endpoint(url: &str) -> bool {
    let Ok(endpoint) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = endpoint.host_str() else {
        return false;
    };
    endpoint.username().is_empty()
        && endpoint.password().is_none()
        && endpoint.query().is_none()
        && endpoint.fragment().is_none()
        && !url.contains(['\\', '\r', '\n', '\t'])
        && (url.starts_with("https://")
            || (url.starts_with("http://") && matches!(host, "127.0.0.1" | "localhost" | "[::1]")))
}

/// A local test issuer may only serve the catalog at its own loopback origin.
/// Never send a real ChatGPT token to a configured provider or gateway.
pub(crate) fn models_url(path: &Path, token: &str) -> Result<String, String> {
    let a = account(path, "chatgpt").ok_or("ChatGPT is not signed in")?;
    if a["access_token"] != token {
        return Err("ChatGPT account changed".into());
    }
    let issuer = a["issuer"].as_str().unwrap_or(DEFAULT_AUTH_BASE);
    if issuer == DEFAULT_AUTH_BASE
        && a["resource"].as_str().unwrap_or(DEFAULT_RESOURCE) == DEFAULT_RESOURCE
    {
        return Ok(format!("{DEFAULT_RESOURCE}/models"));
    }
    if cfg!(debug_assertions)
        && issuer.starts_with("http://")
        && valid_endpoint(issuer)
        && issuer == env_or("JEEVES_AUTH_BASE", DEFAULT_AUTH_BASE)
        && a["resource"] == format!("{issuer}/v1")
    {
        return Ok(format!("{issuer}/v1/models"));
    }
    Err("Unsupported ChatGPT issuer or resource".into())
}

fn http() -> Result<Client, String> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|_| "could not build HTTP client".to_owned())
}

fn random_bytes(length: usize) -> io::Result<Vec<u8>> {
    let mut buffer = vec![0u8; length];
    fs::File::open("/dev/urandom")?.read_exact(&mut buffer)?;
    Ok(buffer)
}

fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn url_encode_form(params: &[(&str, &str)]) -> String {
    params
        .iter()
        .map(|(key, value)| format!("{}={}", percent_encode(key), percent_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn parse_query(query: &str) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        out.insert(percent_decode(key), percent_decode(value));
    }
    out
}

pub(crate) fn read_auth(path: &Path) -> Value {
    checked_auth(path).unwrap_or_else(|_| json!({"api_keys": {}, "accounts": {}}))
}

pub(crate) fn checked_auth(path: &Path) -> io::Result<Value> {
    jeeves_runtime::Store::<Map<String, Value>>::load(path).map(Value::Object)
}

pub(crate) fn edit_auth<R>(
    path: &Path,
    field: &str,
    edit: impl FnOnce(&mut Map<String, Value>) -> R,
) -> io::Result<R> {
    jeeves_runtime::Store::<Value>::open(path)?.update(|auth| {
        if auth.is_null() {
            *auth = json!({});
        }
        let section = auth
            .as_object_mut()
            .ok_or(io::ErrorKind::InvalidData)?
            .entry(field)
            .or_insert_with(|| json!({}));
        Ok(edit(
            section.as_object_mut().ok_or(io::ErrorKind::InvalidData)?,
        ))
    })
}

pub fn account(path: &Path, service: &str) -> Option<Value> {
    read_auth(path)["accounts"].get(service).cloned()
}

fn access_current(account: &Value) -> bool {
    account["access_token"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty())
        && now_seconds() + REFRESH_MARGIN < account["expires_at"].as_f64().unwrap_or_default()
}

pub(crate) fn chatgpt_refresh_pending(path: &Path) -> bool {
    account(path, "chatgpt").is_some_and(|a| !access_current(&a) && a["refresh_failed"] != true)
}

/// Local readiness only. Provider revocation is detected on the next exchange.
pub fn account_ready(path: &Path, service: &str) -> bool {
    let Some(account) = account(path, service) else {
        return false;
    };
    let present = |name: &str| account[name].as_str().is_some_and(|s| !s.trim().is_empty());
    let current = access_current(&account);
    match service {
        "chatgpt" => {
            current
                && account["scopes"]
                    .as_array()
                    .is_none_or(|scopes| scopes.iter().any(|s| s == PLAN_SCOPE))
        }
        "copilot" => current || present("github_token"),
        "vertex" => {
            present("project")
                && (current
                    || read_adc().is_ok_and(|adc| {
                        adc["access_token"]
                            .as_str()
                            .is_some_and(|s| !s.trim().is_empty())
                            || (adc["type"] == "authorized_user"
                                && ["client_id", "refresh_token"].iter().all(|k| {
                                    adc[*k].as_str().is_some_and(|s| !s.trim().is_empty())
                                }))
                    }))
        }
        _ => false,
    }
}

pub fn save_account(path: &Path, service: &str, account: Value) -> Result<(), String> {
    edit_auth(path, "accounts", |entries| {
        entries.insert(service.into(), account);
    })
    .map_err(|e| e.to_string())
}

pub fn remove_account(path: &Path, service: &str) -> Result<bool, String> {
    edit_auth(path, "accounts", |entries| {
        entries.remove(service).is_some()
    })
    .map_err(|e| e.to_string())
}

pub fn account_pool(path: &Path, service: &str) -> Vec<Value> {
    read_auth(path)["account_pool"][service]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn save_account_pool(path: &Path, service: &str, pool: &[Value]) -> Result<(), String> {
    edit_auth(path, "account_pool", |entries| {
        entries.insert(service.into(), json!(pool));
    })
    .map_err(|e| e.to_string())
}

fn account_id(account: &Value) -> String {
    ["email", "subject", "project", "id"]
        .iter()
        .find_map(|key| {
            account[*key]
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "account".to_owned())
}

/// Save a freshly signed-in account; with *new_account* the previous active
/// account moves into the local pool so it can be switched back to.
pub fn store_login_account(
    path: &Path,
    service: &str,
    account: Value,
    new_account: bool,
) -> Result<(), String> {
    if new_account
        && let Some(previous) = account_value(path, service)
        && previous["email"].as_str() != account["email"].as_str()
    {
        let mut pool = account_pool(path, service);
        let mut previous = previous;
        let id = account_id(&previous);
        previous["id"] = json!(id.clone());
        pool.retain(|item| account_id(item) != id);
        pool.push(previous);
        if pool.len() > 20 {
            let excess = pool.len() - 20;
            pool.drain(..excess);
        }
        save_account_pool(path, service, &pool)?;
    }
    save_account(path, service, account)
}

fn account_value(path: &Path, service: &str) -> Option<Value> {
    account(path, service)
}

pub fn switch_account(path: &Path, service: &str, id: &str) -> Result<bool, String> {
    let mut pool = account_pool(path, service);
    let Some(index) = pool
        .iter()
        .position(|item| account_id(item) == id || item["id"].as_str() == Some(id))
    else {
        return Ok(false);
    };
    let mut selected = pool.remove(index);
    if let Some(mut previous) = account(path, service) {
        let previous_id = account_id(&previous);
        previous["id"] = json!(previous_id.clone());
        pool.retain(|item| account_id(item) != previous_id);
        pool.push(previous);
    }
    if let Some(object) = selected.as_object_mut() {
        object.remove("id");
    }
    save_account(path, service, selected)?;
    if pool.len() > 20 {
        let excess = pool.len() - 20;
        pool.drain(..excess);
    }
    save_account_pool(path, service, &pool)?;
    Ok(true)
}

pub fn remove_pool_account(path: &Path, service: &str, id: &str) -> Result<bool, String> {
    let mut pool = account_pool(path, service);
    let before = pool.len();
    pool.retain(|item| account_id(item) != id && item["id"].as_str() != Some(id));
    if pool.len() == before {
        return Ok(false);
    }
    save_account_pool(path, service, &pool)?;
    Ok(true)
}

// OpenAI registers one host per installation and a separate client per account.
fn chatgpt_registration(path: &Path) -> Result<(String, Option<String>), String> {
    let mut bytes = random_bytes(16).map_err(|e| e.to_string())?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    edit_auth(path, "chatgpt_registration", |reg| {
        let host = reg.entry("host_id").or_insert_with(|| {
            json!(format!(
                "urn:uuid:{}-{}-{}-{}-{}",
                &hex[..8],
                &hex[8..12],
                &hex[12..16],
                &hex[16..20],
                &hex[20..]
            ))
        });
        (
            host.as_str().unwrap_or_default().to_owned(),
            reg.get("client_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
        )
    })
    .map_err(|e| e.to_string())
}

async fn chatgpt_identity(
    client: &Client,
    issuer: &str,
    issued: &str,
    nonce: &str,
    token: &Value,
) -> Result<Value, String> {
    let invalid = "ChatGPT ID token did not match this sign-in.";
    let raw = token["id_token"].as_str().ok_or(invalid)?;
    let header = decode_header(raw).map_err(|_| invalid)?;
    if header.alg != Algorithm::RS256 {
        return Err(invalid.into());
    }
    let kid = header.kid.as_deref().ok_or(invalid)?;
    // Keys come from the configured issuer, never from a URL in the token.
    let keys: JwkSet = client
        .get(format!("{issuer}/.well-known/jwks.json"))
        .send()
        .await
        .and_then(|res| res.error_for_status())
        .map_err(|_| "Unable to fetch ChatGPT identity keys.")?
        .json()
        .await
        .map_err(|_| "Invalid ChatGPT identity keys.")?;
    let key = DecodingKey::from_jwk(keys.find(kid).ok_or(invalid)?).map_err(|_| invalid)?;
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
    validation.set_audience(&[issued]);
    validation.set_issuer(&[issuer]);
    validation.leeway = 0;
    let claims = decode::<Value>(raw, &key, &validation)
        .map_err(|_| invalid)?
        .claims;
    if claims["nonce"] != nonce
        || claims["sub"].as_str().is_none_or(|v| v.is_empty())
        || claims.get("azp").is_some_and(|v| v != issued)
    {
        return Err(invalid.into());
    }
    Ok(claims)
}

fn plan_scopes(token: &Value) -> Result<Vec<&str>, String> {
    let scopes: Vec<_> = token["scope"]
        .as_str()
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    if !scopes.contains(&PLAN_SCOPE) {
        return Err(
            "ChatGPT plan access was not granted. Sign in again and review permissions.".into(),
        );
    }
    Ok(scopes)
}

async fn callback_reply(stream: &mut tokio::net::TcpStream, status: &str, message: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{message}"
    );
    let _ = stream.write_all(response.as_bytes()).await;
}

// A browser may open a speculative connection or request a favicon first.
// Only the matching callback can terminate this particular sign-in attempt.
async fn receive_callback(
    listener: TcpListener,
    state: &str,
) -> Result<
    (
        tokio::net::TcpStream,
        std::collections::BTreeMap<String, String>,
    ),
    String,
> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    loop {
        let (mut stream, _) = listener
            .accept()
            .await
            .map_err(|_| "sign-in callback failed")?;
        let request = tokio::time::timeout(Duration::from_secs(2), async {
            let mut reader = BufReader::new((&mut stream).take(16 * 1024));
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                if reader.read_line(&mut headers).await.ok()? == 0 {
                    return None;
                }
            }
            let line = headers
                .lines()
                .next()?
                .strip_prefix("GET /auth/callback?")?;
            let (query, version) = line.split_once(' ')?;
            if !matches!(version, "HTTP/1.0" | "HTTP/1.1") {
                return None;
            }
            let values = parse_query(query);
            // Avoid ambiguous state, client_id or code when fields repeat.
            (values.len() == query.split('&').filter(|pair| !pair.is_empty()).count()
                && values.get("state").map(String::as_str) == Some(state))
            .then_some(values)
        })
        .await;
        if let Ok(Some(values)) = request {
            return Ok((stream, values));
        }
        callback_reply(
            &mut stream,
            "400 Bad Request",
            "Invalid or unrelated sign-in callback.",
        )
        .await;
    }
}

/// ChatGPT browser OAuth with PKCE and a loopback callback.
pub async fn chatgpt_login(
    auth_path: &Path,
    port: u16,
    no_browser: bool,
    prompt: &(dyn Fn(&str, Option<&str>) + Send + Sync),
    new_account: bool,
) -> Result<String, String> {
    let auth_base = env_or("JEEVES_AUTH_BASE", DEFAULT_AUTH_BASE);
    let resource = env_or("JEEVES_OPENAI_RESOURCE", DEFAULT_RESOURCE);
    if !valid_endpoint(&auth_base) {
        return Err("OAuth endpoints must use HTTPS or loopback HTTP".to_owned());
    }
    let std_listener = std::net::TcpListener::bind(("127.0.0.1", port))
        .or_else(|_| std::net::TcpListener::bind(("127.0.0.1", 0)))
        .map_err(|error| format!("could not open callback port: {error}"))?;
    std_listener
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;
    let listener = TcpListener::from_std(std_listener).map_err(|error| error.to_string())?;
    let port = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/auth/callback");
    let (host_id, registered) = chatgpt_registration(auth_path)?;
    let existing = account(auth_path, "chatgpt").filter(|_| !new_account);
    let client_id = existing
        .as_ref()
        .and_then(|v| v["client_id"].as_str().map(str::to_owned))
        .or(registered.filter(|_| !new_account))
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DYNAMIC_CLIENT_ID.to_owned());
    let reauth = client_id != DYNAMIC_CLIENT_ID;
    let verifier = b64url(&random_bytes(32).map_err(|error| error.to_string())?);
    let state = b64url(&random_bytes(32).map_err(|error| error.to_string())?);
    let nonce = b64url(&random_bytes(32).map_err(|error| error.to_string())?);
    let challenge = b64url(&Sha256::digest(verifier.as_bytes()));
    let scope = format!("openid profile email offline_access resource.invoke {PLAN_SCOPE}");
    let mut params = vec![
        ("client_id", client_id.as_str()),
        ("response_type", "code"),
        ("redirect_uri", redirect_uri.as_str()),
        ("scope", scope.as_str()),
        ("resource", resource.as_str()),
        ("state", state.as_str()),
        ("nonce", nonce.as_str()),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("ext_agent_host_id", host_id.as_str()),
    ];
    let email_hint;
    if reauth {
        email_hint = existing
            .as_ref()
            .and_then(|value| value["email"].as_str())
            .unwrap_or("")
            .to_owned();
        if !email_hint.is_empty() {
            params.push(("login_hint", email_hint.as_str()));
        }
    } else {
        params.push(("agent_name_hint", "Jeeves"));
    }
    let url = format!(
        "{auth_base}/api/accounts/authorize?{}",
        url_encode_form(&params)
    );
    prompt(&url, None);
    if !no_browser && std::env::var_os("JEEVES_NO_BROWSER").is_none() {
        super::open_browser(&url);
    }
    let (mut stream, values) =
        tokio::time::timeout(Duration::from_secs(300), receive_callback(listener, &state))
            .await
            .map_err(|_| "sign-in callback timed out")??;
    let result: Result<String, String> = async {
        if values.contains_key("error") {
            return Err("ChatGPT sign-in was not completed".to_owned());
        }
        let code = values
            .get("code")
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "callback did not contain an authorization code".to_owned())?;
        let issued = match values.get("client_id") {
            Some(id) if !id.trim().is_empty() && id != DYNAMIC_CLIENT_ID && (!reauth || *id == client_id) => id.clone(),
            None if reauth => client_id,
            _ => return Err("ChatGPT did not return the expected client registration.".into()),
        };
        if !reauth && !new_account {
            edit_auth(auth_path, "chatgpt_registration", |reg| {
                reg.insert("client_id".into(), json!(issued));
            }).map_err(|e| e.to_string())?;
        }
        let client = http()?;
        let response = client
            .post(format!("{auth_base}/api/accounts/oauth/token"))
            .form(&[
                ("grant_type", "authorization_code"),
                ("client_id", issued.as_str()),
                ("code", code.as_str()),
                ("code_verifier", verifier.as_str()),
                ("redirect_uri", redirect_uri.as_str()),
                ("resource", resource.as_str()),
            ])
            .send()
            .await
            .map_err(|_| "browser code exchange failed".to_owned())?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format!("code exchange failed (HTTP {})", status.as_u16()));
        }
        let token: Value =
            serde_json::from_str(&body).map_err(|_| "invalid token response".to_owned())?;
        let access = token["access_token"]
            .as_str()
            .filter(|v| !v.trim().is_empty())
            .ok_or("token response missing access_token")?;
        let refresh = token["refresh_token"]
            .as_str()
            .filter(|v| !v.trim().is_empty())
            .ok_or("token response missing refresh_token")?;
        let expires_in = token["expires_in"].as_f64().unwrap_or(3600.0);
        let claims = chatgpt_identity(&client, &auth_base, &issued, &nonce, &token).await?;
        if existing.as_ref().and_then(|v| v["subject"].as_str()).is_some_and(|sub| !sub.is_empty() && claims["sub"] != sub) {
            return Err("ChatGPT returned a different account. Add a new account instead.".into());
        }
        let scopes = plan_scopes(&token)?;
        let email = claims["email"].as_str().unwrap_or_default().to_owned();
        store_login_account(auth_path, "chatgpt", json!({
            "access_token":access, "refresh_token":refresh, "expires_at":now_seconds()+expires_in,
            "client_id":issued, "email":email, "subject":claims["sub"], "resource":resource,
            "issuer":auth_base, "scopes":scopes,
        }), new_account)?;
        Ok(email)
    }
    .await;
    let (status, message) = if result.is_ok() {
        ("200 OK", "Signed in to Jeeves. You can close this tab.")
    } else {
        (
            "400 Bad Request",
            "Sign-in failed. Return to Jeeves and try again.",
        )
    };
    callback_reply(&mut stream, status, message).await;
    result
}

/// GitHub Copilot device authorization flow.
pub async fn copilot_login(
    auth_path: &Path,
    prompt: &(dyn Fn(&str, Option<&str>) + Send + Sync),
) -> Result<(), String> {
    let github_base = env_or("JEEVES_GITHUB_BASE", DEFAULT_GITHUB_BASE);
    let github_api_base = env_or("JEEVES_GITHUB_API_BASE", DEFAULT_GITHUB_API_BASE);
    let copilot_base = env_or("JEEVES_COPILOT_BASE", DEFAULT_COPILOT_BASE);
    let client_id = env_or("JEEVES_COPILOT_CLIENT_ID", DEFAULT_COPILOT_CLIENT_ID);
    for endpoint in [&github_base, &github_api_base, &copilot_base] {
        if !valid_endpoint(endpoint) {
            return Err("sign-in endpoints must use HTTPS or loopback HTTP".to_owned());
        }
    }
    let client = http()?;
    let response = client
        .post(format!("{github_base}/login/device/code"))
        .header("Accept", "application/json")
        .header("User-Agent", concat!("jeeves/", env!("CARGO_PKG_VERSION")))
        .form(&[("client_id", client_id.as_str()), ("scope", "read:user")])
        .send()
        .await
        .map_err(|_| "GitHub could not be reached".to_owned())?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "GitHub device authorization failed (HTTP {})",
            status.as_u16()
        ));
    }
    let data: Value = response
        .json()
        .await
        .map_err(|_| "invalid GitHub device response")?;
    let device_code = data["device_code"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .ok_or("GitHub device authorization did not return a device code")?;
    let user_code = data["user_code"]
        .as_str()
        .filter(|value| {
            !value.is_empty()
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        .ok_or("GitHub device authorization did not return a valid user code")?;
    let verify_url = data["verification_uri"]
        .as_str()
        .or_else(|| data["verification_url"].as_str())
        .filter(|url| {
            *url == "https://github.com/login/device"
                || *url == format!("{github_base}/login/device")
        })
        .ok_or("GitHub returned an invalid verification URL")?;
    let expires_in = data["expires_in"].as_u64().unwrap_or(900).min(900);
    if expires_in == 0 {
        return Err("GitHub device code expired".to_owned());
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(expires_in);
    prompt(verify_url, Some(user_code));
    let mut wait = std::env::var("JEEVES_COPILOT_POLL_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or_else(|| {
            data["interval"]
                .as_u64()
                .unwrap_or(5)
                .max(1)
                .saturating_mul(1000)
        })
        .clamp(1, expires_in * 1000);
    let github_token = tokio::time::timeout_at(deadline, async {
        loop {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            if tokio::time::Instant::now() >= deadline {
                return Err("GitHub device code expired");
            }
            let response = client
                .post(format!("{github_base}/login/oauth/access_token"))
                .header("Accept", "application/json")
                .header("User-Agent", concat!("jeeves/", env!("CARGO_PKG_VERSION")))
                .form(&[
                    ("client_id", client_id.as_str()),
                    ("device_code", device_code),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ])
                .send()
                .await
                .map_err(|_| "GitHub token poll failed")?;
            let status = response.status();
            let data: Value = response
                .json()
                .await
                .map_err(|_| "invalid GitHub token response")?;
            match data["error"].as_str() {
                Some("authorization_pending") => continue,
                Some("slow_down") => {
                    let interval = data["interval"].as_u64().unwrap_or(0).min(expires_in);
                    wait = (wait + 5000).max(interval * 1000);
                }
                Some("expired_token") => return Err("GitHub device code expired"),
                Some("access_denied") => return Err("GitHub authorization was declined"),
                None if status.is_success() => {
                    return data["access_token"]
                        .as_str()
                        .filter(|value| !value.trim().is_empty())
                        .map(str::to_owned)
                        .ok_or("GitHub token response missing access_token");
                }
                _ => return Err("GitHub sign-in failed"),
            }
        }
    })
    .await
    .map_err(|_| "GitHub device code expired")??;
    let response = client
        .get(format!("{github_api_base}/copilot_internal/v2/token"))
        .header("Accept", "application/json")
        .header("User-Agent", concat!("jeeves/", env!("CARGO_PKG_VERSION")))
        .header("Authorization", format!("token {github_token}"))
        .send()
        .await
        .map_err(|_| "GitHub Copilot could not be reached".to_owned())?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    let data: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!(
            "GitHub Copilot authorization failed (HTTP {})",
            status.as_u16()
        ));
    }
    let token = data["token"]
        .as_str()
        .or_else(|| data["access_token"].as_str())
        .filter(|value| !value.trim().is_empty())
        .ok_or("Copilot token response missing token")?;
    let expires_at = data["expires_at"]
        .as_f64()
        .or_else(|| {
            data["expires_at"]
                .as_str()
                .and_then(|value| value.parse().ok())
        })
        .unwrap_or_else(|| now_seconds() + 1500.0);
    save_account(
        auth_path,
        "copilot",
        json!({
            "access_token": token,
            "github_token": github_token,
            "expires_at": expires_at,
            "api_base": copilot_base,
        }),
    )?;
    Ok(())
}

/// Refresh ChatGPT/Copilot tokens when they are close to expiry.
async fn refresh_chatgpt(client: &reqwest::Client, saved: &Value) -> Result<Value, String> {
    let mut account = saved.clone();
    let refresh = account["refresh_token"]
        .as_str()
        .ok_or("ChatGPT account has no refresh token")?
        .to_owned();
    let client_id = account["client_id"]
        .as_str()
        .unwrap_or(DYNAMIC_CLIENT_ID)
        .to_owned();
    let resource = account["resource"]
        .as_str()
        .unwrap_or(DEFAULT_RESOURCE)
        .to_owned();
    let auth_base = env_or("JEEVES_AUTH_BASE", DEFAULT_AUTH_BASE);
    if !valid_endpoint(&auth_base)
        || account
            .get("issuer")
            .is_some_and(|v| v != auth_base.as_str())
    {
        return Err("ChatGPT issuer changed. Sign in again.".into());
    }
    let response = client
        .post(format!("{auth_base}/api/accounts/oauth/token"))
        .timeout(Duration::from_secs(12))
        .form(&[
            ("grant_type", "refresh_token"),
            ("client_id", client_id.as_str()),
            ("refresh_token", refresh.as_str()),
            ("resource", resource.as_str()),
        ])
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                "ChatGPT token refresh timed out"
            } else {
                "ChatGPT token refresh connection failed"
            }
            .to_owned()
        })?;
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let body = response.json::<Value>().await.unwrap_or_default();
        let reason = match body["error"]["code"]
            .as_str()
            .or_else(|| body["error"].as_str())
        {
            Some(
                "invalid_grant"
                | "invalid_refresh_token"
                | "refresh_token_expired"
                | "refresh_token_invalidated"
                | "refresh_token_reused"
                | "token_expired",
            ) => "the saved authorization is no longer valid",
            _ => "token refresh failed",
        };
        return Err(format!("ChatGPT {reason} (HTTP {status})"));
    }
    let data: Value =
        serde_json::from_str(&response.text().await.unwrap_or_default()).unwrap_or(Value::Null);
    if data.get("scope").is_some() {
        account["scopes"] = json!(plan_scopes(&data)?);
    }
    let access = data["access_token"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or("refresh response missing access_token")?
        .to_owned();
    if let Some(new_refresh) = data["refresh_token"]
        .as_str()
        .filter(|value| !value.is_empty())
    {
        account["refresh_token"] = json!(new_refresh);
    }
    let expires_in = data["expires_in"].as_f64().unwrap_or(3600.0);
    account["access_token"] = json!(access);
    account["expires_at"] = json!(now_seconds() + expires_in);
    account
        .as_object_mut()
        .expect("saved OAuth account")
        .remove("refresh_failed");
    Ok(account)
}

pub async fn refresh_account(auth_path: &Path, service: &str) -> Result<Option<String>, String> {
    let Some(mut account) = account(auth_path, service) else {
        return Ok(None);
    };
    if service == "chatgpt"
        && account["scopes"]
            .as_array()
            .is_some_and(|s| !s.iter().any(|v| v == PLAN_SCOPE))
    {
        return Err("ChatGPT plan access is missing. Sign in again.".into());
    }
    if access_current(&account) {
        return Ok(account["access_token"].as_str().map(str::to_owned));
    }
    let client = http()?;
    match service {
        "chatgpt" => {
            let result = refresh_chatgpt(&client, &account).await;
            let mut next = result.as_ref().cloned().unwrap_or_else(|_| account.clone());
            if result.is_err() {
                next["refresh_failed"] = json!(true);
            }
            // Do not overwrite a newer login or a credential already rotated by another process.
            let installed = edit_auth(auth_path, "accounts", |entries| {
                if entries.get(service) != Some(&account) {
                    return false;
                }
                entries.insert(service.to_owned(), next.clone());
                true
            })
            .map_err(|e| e.to_string())?;
            if !installed {
                return Ok(crate::host::auth::account(auth_path, service)
                    .filter(access_current)
                    .and_then(|current| current["access_token"].as_str().map(str::to_owned)));
            }
            result
                .map_err(|reason| format!("{reason}. Reauthorize ChatGPT in Settings → Models."))?;
            Ok(next["access_token"].as_str().map(str::to_owned))
        }
        "copilot" => {
            let github_token = account["github_token"]
                .as_str()
                .ok_or("Copilot account has no GitHub token")?
                .to_owned();
            let api_base = env_or("JEEVES_GITHUB_API_BASE", DEFAULT_GITHUB_API_BASE);
            let response = client
                .get(format!("{api_base}/copilot_internal/v2/token"))
                .header("Accept", "application/json")
                .header("User-Agent", concat!("jeeves/", env!("CARGO_PKG_VERSION")))
                .header("Authorization", format!("token {github_token}"))
                .send()
                .await
                .map_err(|_| "Copilot token refresh failed".to_owned())?;
            if !response.status().is_success() {
                return Err("Copilot token refresh failed".to_owned());
            }
            let data: Value = serde_json::from_str(&response.text().await.unwrap_or_default())
                .unwrap_or(Value::Null);
            let token = data["token"]
                .as_str()
                .or_else(|| data["access_token"].as_str())
                .ok_or("Copilot refresh response missing token")?
                .to_owned();
            let expires_at = data["expires_at"]
                .as_f64()
                .or_else(|| {
                    data["expires_at"]
                        .as_str()
                        .and_then(|value| value.parse().ok())
                })
                .unwrap_or_else(|| now_seconds() + 1500.0);
            account["access_token"] = json!(token);
            account["expires_at"] = json!(expires_at);
            save_account(auth_path, service, account)?;
            Ok(Some(token))
        }
        _ => Ok(None),
    }
}

fn vertex_adc_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS")
        && !path.is_empty()
    {
        return Some(PathBuf::from(path));
    }
    std::env::var_os("HOME").map(|home| {
        PathBuf::from(home)
            .join(".config")
            .join("gcloud")
            .join("application_default_credentials.json")
    })
}

fn read_adc() -> Result<Value, String> {
    let path = vertex_adc_path()
        .filter(|p| p.is_file())
        .ok_or("Google ADC was not found. Run `gcloud auth application-default login` first.")?;
    let bytes = fs::read(path).map_err(|_| "Google ADC file could not be read")?;
    serde_json::from_slice(&bytes).map_err(|_| "Google ADC file is not valid JSON".to_owned())
}

fn vertex_account(project: Option<&str>) -> Result<Value, String> {
    let adc = read_adc()?;
    let project = project
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            std::env::var("GOOGLE_CLOUD_PROJECT")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .or_else(|| {
            std::env::var("GOOGLE_PROJECT_ID")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .or_else(|| {
            std::env::var("CLOUDSDK_CORE_PROJECT")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .or_else(|| adc["quota_project_id"].as_str().map(str::to_owned))
        .ok_or_else(|| {
            "Vertex AI needs a Google Cloud project (pass --project or set GOOGLE_CLOUD_PROJECT)."
                .to_owned()
        })?;
    let location = std::env::var("GOOGLE_CLOUD_LOCATION")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            std::env::var("GOOGLE_CLOUD_REGION")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_else(|| "us-central1".to_owned());
    validate_vertex(&project, &location)?;
    Ok(json!({"project":project, "location":location, "adc_path":vertex_adc_path()}))
}

fn validate_vertex(project: &str, location: &str) -> Result<(), String> {
    if [project, location]
        .iter()
        .any(|s| s.is_empty() || !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'))
    {
        return Err("Invalid Google Cloud project or location.".to_owned());
    }
    Ok(())
}

/// Custom loopback fixtures must also issue the ADC token on that origin.
pub fn vertex_endpoint(
    project: &str,
    location: &str,
    base: Option<&str>,
) -> Result<String, String> {
    validate_vertex(project, location)?;
    let expected = vertex_base(project, location);
    if let Some(url) = base.filter(|s| !s.is_empty() && *s != expected) {
        let adc = read_adc()?;
        if valid_endpoint(url)
            && url.starts_with("http://")
            && let Ok(endpoint) = reqwest::Url::parse(url)
            && let Ok(issuer) = reqwest::Url::parse(adc["token_uri"].as_str().unwrap_or(""))
            && issuer.origin() == endpoint.origin()
        {
            return Ok(url.to_owned());
        }
        return Err("Google sign-in requires the built-in Vertex endpoint.".to_owned());
    }
    Ok(expected)
}

pub fn login_vertex(auth_path: &Path, project: Option<&str>) -> Result<(String, String), String> {
    let account = vertex_account(project)?;
    let project = account["project"].as_str().unwrap_or_default().to_owned();
    let location = account["location"].as_str().unwrap_or_default().to_owned();
    save_account(auth_path, "vertex", account)?;
    Ok((project, location))
}

pub async fn verified_vertex_login(auth_path: &Path, project: Option<&str>) -> Result<(), String> {
    exchange_vertex(auth_path, vertex_account(project)?)
        .await
        .map(|_| ())
}

/// Exchange or reuse Google ADC credentials for a Vertex bearer token.
pub async fn vertex_token(auth_path: &Path) -> Result<(String, String, String), String> {
    let Some(account) = account(auth_path, "vertex") else {
        return Err(
            "Vertex is not configured. Run `jeeves login vertex --project PROJECT`.".to_owned(),
        );
    };
    exchange_vertex(auth_path, account).await
}

async fn exchange_vertex(
    auth_path: &Path,
    account: Value,
) -> Result<(String, String, String), String> {
    let project = account["project"].as_str().unwrap_or("").to_owned();
    let location = account["location"]
        .as_str()
        .unwrap_or("us-central1")
        .to_owned();
    if project.is_empty() {
        return Err("Vertex project is missing.".to_owned());
    }
    if account["access_token"]
        .as_str()
        .is_some_and(|value| !value.is_empty())
        && now_seconds() + REFRESH_MARGIN < account["expires_at"].as_f64().unwrap_or(0.0)
    {
        return Ok((
            account["access_token"].as_str().unwrap_or("").to_owned(),
            project,
            location,
        ));
    }
    let adc = read_adc()?;
    let kind = adc["type"].as_str().unwrap_or("");
    let token_uri = env_or(
        "JEEVES_GOOGLE_TOKEN_URL",
        adc["token_uri"]
            .as_str()
            .unwrap_or("https://oauth2.googleapis.com/token"),
    );
    if !valid_endpoint(&token_uri)
        || !(token_uri.starts_with("http://")
            || matches!(
                token_uri.as_str(),
                "https://oauth2.googleapis.com/token"
                    | "https://accounts.google.com/o/oauth2/token"
                    | "https://www.googleapis.com/oauth2/v4/token"
            ))
    {
        return Err("Invalid Google ADC token endpoint.".to_owned());
    }
    let client = http()?;
    let access = if kind == "authorized_user" {
        let client_id = adc["client_id"]
            .as_str()
            .ok_or("Google ADC missing client_id")?;
        let client_secret = adc["client_secret"].as_str().unwrap_or("");
        let refresh = adc["refresh_token"]
            .as_str()
            .ok_or("Google ADC missing refresh_token")?;
        let response = client
            .post(&token_uri)
            .form(&[
                ("grant_type", "refresh_token"),
                ("client_id", client_id),
                ("client_secret", client_secret),
                ("refresh_token", refresh),
            ])
            .send()
            .await
            .map_err(|_| "Google token request failed".to_owned())?;
        if !response.status().is_success() {
            return Err(format!(
                "Google token request failed (HTTP {})",
                response.status().as_u16()
            ));
        }
        let data: Value =
            serde_json::from_str(&response.text().await.unwrap_or_default()).unwrap_or(Value::Null);
        let access = data["access_token"]
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or("Google token response missing access_token")?
            .to_owned();
        let expires_in = data["expires_in"].as_f64().unwrap_or(3600.0);
        let mut updated = account;
        updated["access_token"] = json!(access);
        updated["expires_at"] = json!(now_seconds() + expires_in);
        save_account(auth_path, "vertex", updated)?;
        access
    } else if let Some(token) = adc["access_token"]
        .as_str()
        .filter(|value| !value.is_empty())
    {
        save_account(auth_path, "vertex", account)?;
        token.to_owned()
    } else {
        return Err("Unsupported Google ADC credential type.".to_owned());
    };
    Ok((access, project, location))
}

pub fn vertex_base(project: &str, location: &str) -> String {
    if location == "global" {
        format!(
            "https://aiplatform.googleapis.com/v1/projects/{project}/locations/global/endpoints/openapi"
        )
    } else {
        format!(
            "https://{location}-aiplatform.googleapis.com/v1/projects/{project}/locations/{location}/endpoints/openapi"
        )
    }
}

pub fn account_summary(auth_path: &Path, service: &str) -> Option<String> {
    let account = account(auth_path, service)?;
    Some(match service {
        "chatgpt" => account["email"].as_str().unwrap_or("").to_owned(),
        "copilot" => "GitHub Copilot".to_owned(),
        "vertex" => account["project"].as_str().unwrap_or("").to_owned(),
        _ => String::new(),
    })
}
