use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct AuthServer {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
    polls: Arc<AtomicUsize>,
    exchanges: Arc<AtomicUsize>,
}

impl AuthServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let polls = Arc::new(AtomicUsize::new(0));
        let polls_thread = polls.clone();
        let exchanges = Arc::new(AtomicUsize::new(0));
        let exchanges_thread = exchanges.clone();
        let handle = thread::spawn(move || {
            let mut jwks = json!({"keys": []});
            while !stop_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // On macOS accept can inherit the listener's nonblocking
                        // mode. The synchronous parser needs to wait for the body.
                        stream.set_nonblocking(false).unwrap();
                        serve(&mut stream, &polls_thread, &exchanges_thread, &mut jwks);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(8));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            address,
            stop,
            handle: Some(handle),
            polls,
            exchanges,
        }
    }
    fn base(&self) -> String {
        format!("http://{}", self.address)
    }
}

impl Drop for AuthServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

// Only the public key and signed token leave the disposable Node process.
fn signed_identity(issuer: &str, nonce: &str, mode: &str) -> Value {
    let output = Command::new("node")
        .args([
            "-e",
            r#"
            const {generateKeyPairSync, sign} = require('node:crypto');
            const [iss, nonce, mode] = process.argv.slice(1);
            const {privateKey, publicKey} = generateKeyPairSync('rsa', {modulusLength: 2048});
            const kid = 'local-test';
            const alg = 'RS256';
            const iat = Math.floor(Date.now()/1000);
            const claims = {iss, sub:'test-subject', aud:'client-1', iat, exp:iat+3600,
                nonce:mode === 'wrong-nonce' ? 'different' : nonce};
            const encode = value => Buffer.from(JSON.stringify(value)).toString('base64url');
            const data = encode({alg, kid, typ:'JWT'}) + '.' + encode(claims);
            const signature = sign('RSA-SHA256', Buffer.from(data), privateKey);
            if (mode === 'invalid-signature') signature[0] ^= 1;
            const keys = [{...publicKey.export({format:'jwk'}), alg, kid, use:'sig'}];
            console.log(JSON.stringify({keys, token:data+'.'+signature.toString('base64url')}));
        "#,
            "--",
            issuer,
            nonce,
            mode,
        ])
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("Node.js is required for the local OIDC test issuer");
    assert!(output.status.success(), "test issuer failed");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn serve(stream: &mut TcpStream, polls: &AtomicUsize, exchanges: &AtomicUsize, jwks: &mut Value) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let header_end = loop {
        let Ok(read) = stream.read(&mut buf) else {
            return;
        };
        if read == 0 {
            return;
        }
        raw.extend_from_slice(&buf[..read]);
        if let Some(at) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
            break at;
        }
    };
    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
    let request_line = head.lines().next().unwrap_or("").to_owned();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    let length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let body_start = header_end + 4;
    while raw.len() < body_start + length {
        let Ok(read) = stream.read(&mut buf) else {
            return;
        };
        if read == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..read]);
    }
    let body =
        String::from_utf8_lossy(&raw[body_start..raw.len().min(body_start + length)]).into_owned();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if path.contains("/login/") {
        let headers = head.to_ascii_lowercase();
        if !headers.contains("\r\naccept: application/json")
            || !headers.contains("\r\nuser-agent: jeeves/")
        {
            return respond_json(stream, 400, &json!({"error": "missing headers"}));
        }
    }
    if path == "/.well-known/jwks.json" && method == "GET" {
        respond_json(stream, 200, jwks);
    } else if path.ends_with("/api/accounts/oauth/token") && method == "POST" {
        exchanges.fetch_add(1, Ordering::Relaxed);
        let code = query_param(&format!("?{body}"), "code").unwrap_or_default();
        if code == "bad-code" {
            return respond_json(stream, 400, &json!({"error": "private-exchange-error"}));
        }
        if !body.contains("code_verifier=") || !body.contains("client_id=client-1") {
            return respond_json(stream, 400, &json!({"error": "invalid code exchange"}));
        }
        let (mode, nonce) = code.split_once('.').unwrap();
        let issuer = format!("http://{}", stream.local_addr().unwrap());
        let signed = signed_identity(&issuer, nonce, mode);
        *jwks = json!({"keys": signed["keys"]});
        let payload = json!({
            "access_token": "chatgpt-access",
            "refresh_token": "chatgpt-refresh",
            "id_token": signed["token"],
            "scope": if mode == "missing-plan" { "openid resource.invoke" } else { "openid resource.invoke chatgpt.tokens.use.direct" },
            "expires_in": 3600
        });
        respond_json(stream, 200, &payload);
    } else if path.ends_with("/login/device/code") && method == "POST" {
        let mut device = json!({
            "device_code": "device-123",
            "user_code": "ABCD-EFGH",
            "verification_uri": "https://github.com/login/device",
            "interval": 1,
            "expires_in": 30,
        });
        match path.split('/').nth(1) {
            Some("bad-uri") => {
                device["verification_uri"] = json!("https://github.com.evil.test/login/device")
            }
            Some("blank-user") => device["user_code"] = json!(""),
            Some("blank-device") => device["device_code"] = json!(" "),
            Some("expired") => device["expires_in"] = json!(0),
            Some("slow") => device["expires_in"] = json!(1),
            Some("rejected") => {
                return respond_json(
                    stream,
                    400,
                    &json!({"error_description": "private-device-error"}),
                );
            }
            _ => {}
        }
        respond_json(stream, 200, &device);
    } else if path.ends_with("/login/oauth/access_token") && method == "POST" {
        let count = polls.fetch_add(1, Ordering::Relaxed);
        match path.split('/').nth(1) {
            Some("denied") => return respond_json(stream, 200, &json!({"error": "access_denied"})),
            Some("slow") => return respond_json(stream, 200, &json!({"error": "slow_down"})),
            Some("unknown") => {
                return respond_json(stream, 200, &json!({"error": "private-poll-error"}));
            }
            _ => {}
        }
        if count == 0 {
            respond_json(stream, 200, &json!({"error": "authorization_pending"}));
        } else {
            respond_json(stream, 200, &json!({"access_token": "github-token"}));
        }
    } else if path.ends_with("/copilot_internal/v2/token") {
        respond_json(
            stream,
            200,
            &json!({"token": "copilot-token", "expires_at": now + 3600}),
        );
    } else if path.ends_with("/oauth2/token") {
        respond_json(
            stream,
            200,
            &json!({"access_token": "vertex-token", "expires_in": 3600}),
        );
    } else if path.ends_with("/chat/completions") {
        if path.starts_with("/anonymous/") && head.to_lowercase().contains("authorization:") {
            return respond_json(stream, 403, &json!({"error": "unexpected credentials"}));
        }
        let chunks = vec![
            json!({"choices":[{"delta":{"role":"assistant","content":"Signed provider reply"},"finish_reason":null}]}),
            json!({"choices":[{"delta":{},"finish_reason":"stop"}]}),
        ];
        let mut sse = String::new();
        for chunk in chunks {
            sse.push_str(&format!("data: {chunk}\n\n"));
        }
        sse.push_str("data: [DONE]\n\n");
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            sse.len(),
            sse
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    } else if path.contains("/authorize") {
        respond_json(stream, 200, &json!({"ok": true}));
    } else if path.contains("/auth/callback") {
        let _ = stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
    } else {
        respond_json(stream, 404, &json!({"error": "not found", "body": body}));
    }
}

fn respond_json(stream: &mut TcpStream, status: u16, value: &Value) {
    let body = value.to_string();
    let response = format!(
        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_agent-general")
}

fn run_env(
    home: &Path,
    args: &[&str],
    stdin: Option<&str>,
    cwd: &Path,
    extra: &[(&str, &str)],
) -> (i32, String, String) {
    let mut command = Command::new(bin());
    command
        .args(args)
        .env("JEEVES_HOME", home)
        .env("JEEVES_NO_BROWSER", "1")
        .env_remove("OPENAI_API_KEY")
        .env_remove("DEEPSEEK_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .current_dir(cwd);
    for (key, value) in extra {
        command.env(key, value);
    }
    let mut child = command.spawn().unwrap();
    if let Some(input) = stdin {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(value) = u8::from_str_radix(
                std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("00"),
                16,
            )
        {
            out.push(value);
            index += 3;
        } else {
            out.push(if bytes[index] == b'+' {
                b' '
            } else {
                bytes[index]
            });
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_param(url: &str, key: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    for pair in query.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        if percent_decode(name) == key {
            return Some(percent_decode(value));
        }
    }
    None
}

fn start_chatgpt(oauth_home: &Path, base: &str) -> (std::process::Child, String, String, String) {
    let mut child = Command::new(bin())
        .args(["login", "chatgpt", "--no-browser", "--port", "0"])
        .env("JEEVES_HOME", oauth_home)
        .env("JEEVES_AUTH_BASE", base)
        .env("JEEVES_NO_BROWSER", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(child.stdout.as_mut().unwrap());
    let mut authorize_url = String::new();
    for _ in 0..20 {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 {
            break;
        }
        if line.trim().starts_with("http://") {
            authorize_url = line.trim().to_owned();
            break;
        }
    }
    assert!(!authorize_url.is_empty(), "authorize URL was not printed");
    let redirect_uri = query_param(&authorize_url, "redirect_uri").unwrap();
    let state = query_param(&authorize_url, "state").unwrap();
    let nonce = query_param(&authorize_url, "nonce").unwrap();
    assert_eq!(
        query_param(&authorize_url, "code_challenge_method").as_deref(),
        Some("S256")
    );
    let challenge = query_param(&authorize_url, "code_challenge").unwrap();
    assert_eq!(challenge.len(), 43);
    assert_eq!(state.len(), 43);
    assert_ne!(challenge, state);
    let authority = redirect_uri
        .strip_prefix("http://127.0.0.1:")
        .unwrap()
        .strip_suffix("/auth/callback")
        .unwrap();
    (child, format!("127.0.0.1:{authority}"), state, nonce)
}

fn callback(authority: &str, path: &str) -> String {
    let mut stream = TcpStream::connect(authority).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    write!(stream, "GET {path} HTTP/1.1\r\n").unwrap();
    write!(stream, "Host: {authority}\r\nConnection: close\r\n\r\n").unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

fn assert_no_login(home: &Path, provider: &str) {
    let path = home.join("general/auth.json");
    if path.exists() {
        let auth: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(auth["accounts"][provider].is_null());
    }
}

#[test]
fn chatgpt_failed_callback_never_reports_success_or_leaks_details() {
    let server = AuthServer::start();
    for (mode, exchanges) in [
        ("denied", 0),
        ("missing-client", 0),
        ("bad-code", 1),
        ("wrong-nonce", 1),
        ("invalid-signature", 1),
        ("missing-plan", 1),
    ] {
        let home = tempfile::tempdir().unwrap();
        let (child, authority, state, nonce) = start_chatgpt(home.path(), &server.base());
        let before = server.exchanges.load(Ordering::Relaxed);
        let query = match mode {
            "denied" => "error=private-callback-error".to_owned(),
            "missing-client" => format!("code=valid.{nonce}"),
            "bad-code" => "code=bad-code&client_id=client-1".to_owned(),
            _ => format!("code={mode}.{nonce}&client_id=client-1"),
        };
        let response = callback(&authority, &format!("/auth/callback?state={state}&{query}"));
        let output = child.wait_with_output().unwrap();
        assert!(response.starts_with("HTTP/1.1 400"), "{mode}");
        assert!(!output.status.success(), "{mode}");
        assert_eq!(
            server.exchanges.load(Ordering::Relaxed) - before,
            exchanges,
            "{mode}"
        );
        let combined = format!(
            "{response}{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!combined.contains("private-"));
        assert!(!combined.contains("bad-code"));
        assert!(!combined.contains("chatgpt-access"));
        assert!(!combined.contains("chatgpt-refresh"));
        assert_no_login(home.path(), "chatgpt");
    }
}

#[test]
fn copilot_rejects_invalid_codes_urls_and_failed_authorizations() {
    let server = AuthServer::start();
    for (mode, expected, polls) in [
        ("bad-uri", "invalid verification URL", 0),
        ("blank-user", "valid user code", 0),
        ("blank-device", "device code", 0),
        ("expired", "expired", 0),
        ("rejected", "HTTP 400", 0),
        ("denied", "declined", 1),
        ("unknown", "GitHub sign-in failed", 1),
        ("slow", "expired", 1),
    ] {
        let home = tempfile::tempdir().unwrap();
        let base = format!("{}/{mode}", server.base());
        let before = server.polls.load(Ordering::Relaxed);
        let (rc, out, err) = run_env(
            home.path(),
            &["login", "copilot"],
            None,
            home.path(),
            &[
                ("JEEVES_GITHUB_BASE", &base),
                ("JEEVES_GITHUB_API_BASE", &base),
                ("JEEVES_COPILOT_BASE", &base),
                ("JEEVES_COPILOT_POLL_MS", "10"),
            ],
        );
        assert_ne!(rc, 0, "{mode}");
        let output = format!("{out}{err}");
        assert!(output.contains(expected), "{mode}: {output}");
        assert!(!output.contains("private-"));
        assert!(!output.contains("device-123"));
        assert!(!output.contains("evil.test"));
        assert_eq!(
            server.polls.load(Ordering::Relaxed) - before,
            polls,
            "{mode}"
        );
        assert_no_login(home.path(), "copilot");
    }
}

#[test]
fn oauth_endpoints_require_exact_loopback_hosts_and_no_user_info() {
    let server = AuthServer::start();
    let base = server.base();
    for endpoint in [
        "http://127.0.0.1.evil.test",
        "http://localhost.evil.test",
        "http://localhost@evil.test",
        "https://user:password@example.test",
    ] {
        let home = tempfile::tempdir().unwrap();
        let (rc, out, err) = run_env(
            home.path(),
            &["login", "copilot"],
            None,
            home.path(),
            &[
                ("JEEVES_GITHUB_BASE", &base),
                ("JEEVES_GITHUB_API_BASE", &base),
                ("JEEVES_COPILOT_BASE", endpoint),
                ("JEEVES_COPILOT_POLL_MS", "10"),
            ],
        );
        assert_ne!(rc, 0);
        assert!(format!("{out}{err}").contains("HTTPS or loopback HTTP"));
        assert_no_login(home.path(), "copilot");
    }
}

#[test]
fn chatgpt_oauth_copilot_device_and_vertex_adc() {
    let server = AuthServer::start();
    let base = server.base();
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let oauth_home = temp.path().join("oauth-home");
    std::fs::create_dir_all(&oauth_home).unwrap();

    // 1. ChatGPT browser OAuth: drive the loopback callback from the printed URL.
    let (child, authority, state, nonce) = start_chatgpt(&oauth_home, &base);
    drop(TcpStream::connect(&authority).unwrap());
    for path in [
        "/favicon.ico".to_owned(),
        format!("/other?code=oauth-code&state={state}"),
        "/auth/callback?error=private-error&state=wrong".to_owned(),
        format!("/auth/callback?code=oauth-code&state=wrong&state={state}"),
    ] {
        let response = callback(&authority, &path);
        assert!(response.starts_with("HTTP/1.1 400"));
        assert!(!response.contains("private-error"));
        assert!(!response.contains(&state));
        assert_no_login(&oauth_home, "chatgpt");
    }
    let response = callback(
        &authority,
        &format!("/auth/callback?code=valid.{nonce}&state={state}&client_id=client-1"),
    );
    assert!(response.contains("200 OK"), "{response}");
    assert!(response.contains("Cache-Control: no-store"));
    assert!(!response.contains("chatgpt-access"));
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "chatgpt login exited with {}",
        output.status
    );
    let auth: Value = serde_json::from_str(
        &std::fs::read_to_string(oauth_home.join("general").join("auth.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        auth["accounts"]["chatgpt"]["access_token"],
        "chatgpt-access"
    );
    assert_eq!(auth["accounts"]["chatgpt"]["subject"], "test-subject");
    let config: Value = serde_json::from_str(
        &std::fs::read_to_string(oauth_home.join("general").join("config.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(config["auth"], "chatgpt");

    // 2. Copilot device flow and a model request using the stored Copilot token.
    let copilot_home = temp.path().join("copilot-home");
    std::fs::create_dir_all(&copilot_home).unwrap();
    let copilot_env = [
        ("JEEVES_GITHUB_BASE", base.as_str()),
        ("JEEVES_GITHUB_API_BASE", base.as_str()),
        ("JEEVES_COPILOT_BASE", base.as_str()),
        ("JEEVES_COPILOT_POLL_MS", "10"),
    ];
    let (rc, stdout, stderr) = run_env(
        &copilot_home,
        &["login", "copilot"],
        None,
        &project,
        &copilot_env,
    );
    assert_eq!(rc, 0, "{stderr}");
    assert!(
        stdout.contains("ABCD-EFGH") && stdout.contains("login/device"),
        "{stdout}"
    );
    assert!(server.polls.load(Ordering::Relaxed) >= 2);
    let (rc, stdout, stderr) = run_env(&copilot_home, &["-p", "hi"], None, &project, &copilot_env);
    assert_eq!(rc, 0, "{stderr}");
    assert!(stdout.contains("Signed provider reply"), "{stdout}");

    // 3. Vertex ADC configuration and a model request using the Google token.
    let vertex_home = temp.path().join("vertex-home");
    let adc_home = temp.path().join("adc-home");
    std::fs::create_dir_all(adc_home.join(".config").join("gcloud")).unwrap();
    std::fs::create_dir_all(&vertex_home).unwrap();
    std::fs::write(
        adc_home
            .join(".config")
            .join("gcloud")
            .join("application_default_credentials.json"),
        json!({
            "type": "authorized_user",
            "client_id": "adc-client",
            "client_secret": "adc-secret",
            "refresh_token": "adc-refresh",
            "token_uri": format!("{base}/oauth2/token")
        })
        .to_string(),
    )
    .unwrap();
    let vertex_env = [
        ("HOME", adc_home.to_str().unwrap()),
        ("JEEVES_GOOGLE_TOKEN_URL", ""),
    ];
    let (rc, stdout, stderr) = run_env(
        &vertex_home,
        &["login", "vertex", "--project", "test-project"],
        None,
        &project,
        &vertex_env,
    );
    assert_eq!(rc, 0, "{stderr}");
    assert!(stdout.contains("test-project"), "{stdout}");
    let (rc, stdout, stderr) = run_env(
        &vertex_home,
        &[
            "--provider",
            "vertex",
            "--model",
            "gemini-test",
            "--api-base",
            &format!("{base}/v1"),
            "-p",
            "hi",
        ],
        None,
        &project,
        &vertex_env,
    );
    assert_eq!(rc, 0, "{stderr}");
    assert!(stdout.contains("Signed provider reply"), "{stdout}");
}

#[test]
fn anonymous_connection_does_not_send_an_environment_key() {
    let server = AuthServer::start();
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join("general")).unwrap();
    std::fs::write(
        home.path().join("general/config.json"),
        json!({
            "provider":"openai-chat", "auth":"none", "model":"offline-test",
            "api_base": format!("{}/anonymous",server.base()), "api_key_env":"OPENAI_API_KEY"
        })
        .to_string(),
    )
    .unwrap();
    let (rc, stdout, stderr) = run_env(
        home.path(),
        &["-p", "hi"],
        None,
        project.path(),
        &[("OPENAI_API_KEY", "irrelevant-test-value")],
    );
    assert_eq!(rc, 0, "{stderr}");
    assert!(stdout.contains("Signed provider reply"), "{stdout}");
}
