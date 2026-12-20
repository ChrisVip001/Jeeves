use serde_json::Value;
use std::{
    io::{Read, Write},
    net::TcpStream,
    process::Command,
    time::Duration,
};

fn request(port: u16, token: &str, method: &str, path: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let body = if method == "POST" { "{}" } else { "" };
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len(),
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

#[test]
fn daemon_starts_background_service_from_a_fresh_profile() {
    let profile = tempfile::tempdir().unwrap();
    let launch = Command::new(env!("CARGO_BIN_EXE_jeevesd"))
        .env("JEEVES_HOME", profile.path())
        .arg("--background")
        .output()
        .unwrap();
    assert!(
        launch.status.success(),
        "{}",
        String::from_utf8_lossy(&launch.stderr)
    );
    let state: Value = serde_json::from_slice(&launch.stdout).unwrap();
    let port = u16::try_from(state["port"].as_u64().unwrap()).unwrap();
    let (_, token) = state["url"]
        .as_str()
        .unwrap()
        .split_once("?token=")
        .unwrap();

    let followups = request(port, token, "GET", "/api/follow-ups");
    let shutdown = request(port, token, "POST", "/api/shutdown");
    assert!(shutdown.starts_with("HTTP/1.1 200"));
    assert!(followups.starts_with("HTTP/1.1 200"));
    let (_, body) = followups.split_once("\r\n\r\n").unwrap();
    let view: Value = serde_json::from_str(body).unwrap();
    assert_eq!(view["enabled"], true);
    assert_eq!(view["device_enabled"], true);
    assert_eq!(view["items"], serde_json::json!([]));
}
