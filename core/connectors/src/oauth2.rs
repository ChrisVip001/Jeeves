//! Browser OAuth2 (authorization code + PKCE) for connectors that talk to a provider
//! directly: mail (IMAP/SMTP XOAUTH2) and calendar (CalDAV bearer).
//!
//! `connectors.json` holds the *app registration* (client id, endpoints, scopes), never a
//! password. The person signs in once in the browser; the token lives in
//! `<home>/connector-auth/<connector>.json` (0600) and refreshes itself on use.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

pub const CALLBACK_PORT: u16 = 41767;
pub const CALLBACK_PATH: &str = "/callback";
const SIGN_IN_TIMEOUT: Duration = Duration::from_mins(5);
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
const AUTH_DIR: &str = "connector-auth";
/// A token that expires inside this window is refreshed before use.
const HEADROOM: i64 = 300;

/// A provider app registration. `provider` fills endpoints and scopes for known services.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OAuthApp {
    #[serde(default)]
    pub provider: Option<Provider>,
    pub client_id: String,
    /// `env:VAR` or a SecretStore account. Optional: public desktop clients have none.
    #[serde(default)]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub auth_url: Option<String>,
    #[serde(default)]
    pub token_url: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Google,
    Microsoft,
}

/// Which connector asks, so a preset picks the right scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    Mail,
    Calendar,
}

pub struct Endpoints {
    pub auth_url: String,
    pub token_url: String,
    pub scopes: Vec<String>,
}

/// Validate an HTTPS endpoint with a host and without embedded credentials or fragments.
pub fn https_url(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && u.fragment().is_none()
    })
}

impl OAuthApp {
    /// Resolve presets and explicit overrides into HTTPS endpoints and scopes.
    pub fn endpoints(&self, usage: Use) -> Result<Endpoints> {
        let (auth, token, scopes): (&str, &str, &[&str]) = match (self.provider, usage) {
            (Some(Provider::Google), Use::Mail) => (
                "https://accounts.google.com/o/oauth2/v2/auth",
                "https://oauth2.googleapis.com/token",
                &["https://mail.google.com/"],
            ),
            (Some(Provider::Google), Use::Calendar) => (
                "https://accounts.google.com/o/oauth2/v2/auth",
                "https://oauth2.googleapis.com/token",
                &["https://www.googleapis.com/auth/calendar.readonly"],
            ),
            (Some(Provider::Microsoft), Use::Mail) => (
                "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
                "https://login.microsoftonline.com/common/oauth2/v2.0/token",
                &[
                    "https://outlook.office.com/IMAP.AccessAsUser.All",
                    "https://outlook.office.com/SMTP.Send",
                    "offline_access",
                ],
            ),
            (Some(Provider::Microsoft), Use::Calendar) => {
                bail!("Microsoft does not offer CalDAV; use a custom provider or a .ics feed")
            }
            (None, _) => ("", "", &[]),
        };
        let pick = |own: &Option<String>, preset: &str, what: &str| -> Result<String> {
            let value = own.clone().unwrap_or_else(|| preset.to_string());
            anyhow::ensure!(https_url(&value), "oauth.{what} must be an HTTPS URL");
            Ok(value)
        };
        let scopes = if self.scopes.is_empty() {
            scopes.iter().map(|s| (*s).to_string()).collect()
        } else {
            self.scopes.clone()
        };
        anyhow::ensure!(!scopes.is_empty(), "oauth.scopes must not be empty");
        Ok(Endpoints {
            auth_url: pick(&self.auth_url, auth, "auth_url")?,
            token_url: pick(&self.token_url, token, "token_url")?,
            scopes,
        })
    }

    pub fn validate(&self, usage: Use) -> Result<()> {
        anyhow::ensure!(
            !self.client_id.trim().is_empty(),
            "oauth.client_id must not be empty"
        );
        self.endpoints(usage).map(|_| ())
    }

    fn secret(&self, home: &Path) -> Result<Option<String>> {
        self.client_secret
            .as_deref()
            .map(|source| {
                crate::config::resolve_secret(home, source)
                    .context("the OAuth client secret was not found at its configured pointer")
            })
            .transpose()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Token {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    pub expires_at: i64,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn token_path(home: &Path, connector: &str) -> PathBuf {
    home.join(AUTH_DIR).join(format!("{connector}.json"))
}

/// Rereads the stored token once the refresh lock is held: another caller may have refreshed it
/// while this one waited.
fn reload_after_wait(home: &Path, connector: &str, stale: Token) -> Token {
    load(home, connector).unwrap_or(stale)
}

/// Google issues a refresh token only when the authorization asks for offline access.
fn request_offline_access(url: &mut reqwest::Url) {
    url.query_pairs_mut()
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent");
}

pub fn load(home: &Path, connector: &str) -> Option<Token> {
    serde_json::from_str(&std::fs::read_to_string(token_path(home, connector)).ok()?).ok()
}

pub fn save(home: &Path, connector: &str, token: &Token) -> Result<()> {
    let path = token_path(home, connector);
    std::fs::create_dir_all(path.parent().expect("it has a parent"))?;
    std::fs::write(&path, serde_json::to_vec_pretty(token)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// Remove the stored token. Returns whether there was one.
pub fn logout(home: &Path, connector: &str) -> Result<bool> {
    let path = token_path(home, connector);
    if !path.exists() {
        return Ok(false);
    }
    std::fs::remove_file(path)?;
    Ok(true)
}

/// A bearer token for the connector, refreshed when stale.
pub async fn access_token(
    app: &OAuthApp,
    usage: Use,
    home: &Path,
    connector: &str,
) -> Result<String> {
    static REFRESH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let Some(token) = load(home, connector) else {
        bail!(
            "not signed in to {connector} yet: press Authorize in Connections or run `jeeves connector {connector} login`"
        );
    };
    if token.expires_at - HEADROOM > now() {
        return Ok(token.access_token);
    }
    let _guard = REFRESH.lock().await;
    let token = reload_after_wait(home, connector, token);
    if token.expires_at - HEADROOM > now() {
        return Ok(token.access_token);
    }
    let refresh = token
        .refresh_token
        .clone()
        .context("the sign-in has expired and has no refresh token; sign in again")?;
    let endpoints = app.endpoints(usage)?;
    let mut form = vec![
        ("grant_type", "refresh_token".to_string()),
        ("refresh_token", refresh.clone()),
        ("client_id", app.client_id.clone()),
    ];
    if let Some(secret) = app.secret(home)? {
        form.push(("client_secret", secret));
    }
    let mut fresh = exchange(&endpoints.token_url, &form).await?;
    fresh.refresh_token.get_or_insert(refresh);
    save(home, connector, &fresh)?;
    Ok(fresh.access_token)
}

async fn exchange(token_url: &str, form: &[(&str, String)]) -> Result<Token> {
    let response = reqwest::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("jeeves/", env!("CARGO_PKG_VERSION")))
        .build()?
        .post(token_url)
        .form(form)
        .send()
        .await
        .context("could not reach the OAuth token endpoint")?;
    let status = response.status();
    let body: Value = response
        .json()
        .await
        .context("the OAuth token endpoint did not return JSON")?;
    if !status.is_success() {
        bail!(
            "the provider refused the token request: {}",
            body.get("error").and_then(Value::as_str).unwrap_or("error")
        );
    }
    let access_token = body
        .get("access_token")
        .and_then(Value::as_str)
        .context("the token reply has no access_token")?
        .to_string();
    Ok(Token {
        access_token,
        refresh_token: body
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::to_string),
        expires_at: now()
            + body
                .get("expires_in")
                .and_then(Value::as_i64)
                .unwrap_or(3600),
    })
}

/// Browser sign-in. `ready` receives the authorization URL once the callback port is bound.
pub async fn login(
    app: &OAuthApp,
    usage: Use,
    home: &Path,
    connector: &str,
    ready: &(dyn Fn(&str) + Send + Sync),
) -> Result<i64> {
    let endpoints = app.endpoints(usage)?;
    let secret = app.secret(home)?;
    let state = random(16);
    let verifier = random(32);
    let challenge = base64url_nopad(&Sha256::digest(verifier.as_bytes()));
    let redirect = format!("http://127.0.0.1:{CALLBACK_PORT}{CALLBACK_PATH}");
    let mut url = reqwest::Url::parse(&endpoints.auth_url)?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &app.client_id)
        .append_pair("redirect_uri", &redirect)
        .append_pair("scope", &endpoints.scopes.join(" "))
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");
    if app.provider == Some(Provider::Google) {
        request_offline_access(&mut url);
    }
    let listener = TcpListener::bind(("127.0.0.1", CALLBACK_PORT))
        .await
        .with_context(|| format!("port {CALLBACK_PORT} is taken (is another sign-in open?)"))?;
    ready(url.as_str());
    let code = tokio::time::timeout(SIGN_IN_TIMEOUT, wait_for_code(listener, &state))
        .await
        .map_err(|_| anyhow::anyhow!("waited for the authorisation and gave up"))??;
    let mut form = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code),
        ("redirect_uri", redirect),
        ("client_id", app.client_id.clone()),
        ("code_verifier", verifier),
    ];
    if let Some(secret) = secret {
        form.push(("client_secret", secret));
    }
    let token = exchange(&endpoints.token_url, &form).await?;
    save(home, connector, &token)?;
    Ok(token.expires_at)
}

async fn wait_for_code(listener: TcpListener, expected: &str) -> Result<String> {
    loop {
        let (mut stream, _) = listener.accept().await?;
        let mut buffer = vec![0u8; 8192];
        let n = stream.read(&mut buffer).await.unwrap_or(0);
        let request = String::from_utf8_lossy(&buffer[..n]).into_owned();
        let Some(target) = request
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
        else {
            continue;
        };
        let Ok(url) = reqwest::Url::parse(&format!("http://127.0.0.1{target}")) else {
            continue;
        };
        if url.path() != CALLBACK_PATH {
            continue;
        }
        let pair = |key: &str| {
            url.query_pairs()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.into_owned())
        };
        let ok = pair("state").as_deref() == Some(expected);
        let code = pair("code").filter(|_| ok);
        let page = if code.is_some() {
            "Authorised. You can close this page."
        } else {
            "Authorisation did not complete. Retry from Jeeves."
        };
        let body = format!("<!doctype html><meta charset=utf-8><p>{page}</p>");
        let reply = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(reply.as_bytes()).await;
        if let Some(code) = code {
            return Ok(code);
        }
        if ok {
            bail!(
                "the provider denied the authorisation: {}",
                pair("error").unwrap_or_default()
            );
        }
    }
}

/// base64url, no padding. Alphabet per RFC 4648 §5.
pub fn base64url_nopad(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

fn random(bytes: usize) -> String {
    use rand::RngCore;
    let mut buf = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut buf);
    base64url_nopad(&buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_matches_the_rfc_vector() {
        let digest = Sha256::digest(b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
        assert_eq!(
            base64url_nopad(&digest),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn presets_fill_endpoints_and_custom_needs_https() {
        let google = OAuthApp {
            provider: Some(Provider::Google),
            client_id: "id".into(),
            client_secret: None,
            auth_url: None,
            token_url: None,
            scopes: vec![],
        };
        let endpoints = google.endpoints(Use::Mail).unwrap();
        assert!(endpoints.token_url.starts_with("https://"));
        assert_eq!(endpoints.scopes, ["https://mail.google.com/"]);
        let custom = OAuthApp {
            provider: None,
            auth_url: Some("http://idp.example/auth".into()),
            token_url: Some("https://idp.example/token".into()),
            scopes: vec!["cal".into()],
            ..google.clone()
        };
        assert!(custom.endpoints(Use::Calendar).is_err());
        let microsoft = OAuthApp {
            provider: Some(Provider::Microsoft),
            ..google
        };
        assert!(microsoft.endpoints(Use::Calendar).is_err());
    }

    #[test]
    fn tokens_are_stored_privately_and_removed_on_logout() {
        let home = tempfile::tempdir().unwrap();
        let token = Token {
            access_token: "a".into(),
            refresh_token: None,
            expires_at: 1,
        };
        save(home.path(), "email", &token).unwrap();
        assert_eq!(load(home.path(), "email").unwrap().access_token, "a");
        assert!(logout(home.path(), "email").unwrap());
        assert!(!logout(home.path(), "email").unwrap());
    }
}
