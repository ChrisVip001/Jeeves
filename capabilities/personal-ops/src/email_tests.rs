use super::*;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn config(imap_port: u16, smtp_port: u16) -> EmailConfig {
    serde_json::from_value(json!({
        "username":"alice@example.com",
        "oauth":{"provider":"google","client_id":"fixture"},
        "from":"Alice <alice@example.com>",
        "imap":{"host":"127.0.0.1","port":imap_port,"security":"plain"},
        "smtp":{"host":"127.0.0.1","port":smtp_port,"security":"plain"},
        "allow_recipients":["bob@example.com"],
        "live":true
    }))
    .unwrap()
}

fn signed_in(home: &std::path::Path) {
    jeeves_connectors::oauth2::save(
        home,
        "email",
        &jeeves_connectors::oauth2::Token {
            access_token: "fixture-token".into(),
            refresh_token: None,
            expires_at: i64::MAX / 2,
        },
    )
    .unwrap();
}

async fn ctx() -> ToolCtx {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    signed_in(&home);
    let pool = jeeves_state::open(&home.join("state.db")).await.unwrap();
    let _ = dir.keep();
    ToolCtx {
        on_uncertain: None,
        resource_lease: None,
        worktree: None,
        task_run_id: None,
        invocation_id: None,
        edit_checks: None,
        activate: None,
        cwd: None,
        approval: None,
        jobs: None,
        computer_use: None,
        turn_limits: Arc::new(jeeves_tool_api::TurnLimits::default()),
        session_id: "test".into(),
        facts: jeeves_state::Facts::new(pool.clone()),
        episodes: jeeves_state::Episodes::new(pool.clone()),
        chat: jeeves_state::Chat::new(pool),
        home,
        on_delta: None,
        tenant_memory: false,
        delegation_tools: None,
        web_receipt: None,
    }
}

#[tokio::test]
async fn imap_tls_handshake_failure_is_an_error_without_a_global_crypto_provider() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        stream.write_all(b"not a TLS server\r\n").await.unwrap();
    });
    let tcp = tokio::net::TcpStream::connect(address).await.unwrap();
    let result = tls_connect("localhost", tcp).await;
    assert!(result.is_err(), "plaintext must not be accepted as TLS");
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("IMAP TLS handshake failed")
    );
    server.await.unwrap();
}

#[test]
fn smtp_tls_and_starttls_transport_build_without_a_global_crypto_provider() {
    let mut config = config(993, 465);
    config.smtp.host = "smtp.example.invalid".into();
    for security in [MailSecurity::Tls, MailSecurity::Starttls] {
        config.smtp.security = security;
        assert!(smtp_transport(&config, "fixture-password").is_ok());
    }
}

fn base64_decode(text: &str) -> Vec<u8> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        _ => 63,
    };
    let (mut out, mut bits, mut acc) = (Vec::new(), 0, 0u32);
    for c in text.bytes().filter(|c| *c != b'=') {
        acc = acc << 6 | u32::from(value(c));
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

async fn fake_imap() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();
        writer.write_all(b"* OK fake imap ready\r\n").await.unwrap();
        while let Ok(Some(line)) = lines.next_line().await {
            let tag = line.split_whitespace().next().unwrap_or("*").to_string();
            let upper = line.to_ascii_uppercase();
            if upper.contains("AUTHENTICATE XOAUTH2") {
                writer.write_all(b"+ \r\n").await.unwrap();
                let proof = lines.next_line().await.unwrap().unwrap();
                let decoded = String::from_utf8_lossy(&base64_decode(&proof)).into_owned();
                assert_eq!(
                    decoded,
                    "user=alice@example.com\x01auth=Bearer fixture-token\x01\x01"
                );
                writer
                    .write_all(format!("{tag} OK logged in\r\n").as_bytes())
                    .await
                    .unwrap();
            } else if upper.contains("EXAMINE") {
                writer.write_all(format!("* 1 EXISTS\r\n* OK [UIDVALIDITY 45] valid\r\n* OK [UIDNEXT 8] next\r\n{tag} OK examined\r\n").as_bytes()).await.unwrap();
            } else if upper.contains("SELECT") {
                writer
                    .write_all(format!("* 1 EXISTS\r\n{tag} OK selected\r\n").as_bytes())
                    .await
                    .unwrap();
            } else if upper.contains("UID SEARCH") {
                writer
                    .write_all(format!("* SEARCH 7\r\n{tag} OK search\r\n").as_bytes())
                    .await
                    .unwrap();
            } else if upper.contains("UID FETCH") {
                let raw = b"From: Carol <carol@example.com>\r\nSubject: Hello\r\n\r\nA useful message\r\n";
                writer
                    .write_all(format!("* 1 FETCH (UID 7 BODY[] {{{}}}\r\n", raw.len()).as_bytes())
                    .await
                    .unwrap();
                writer.write_all(raw).await.unwrap();
                writer.write_all(b")\r\n").await.unwrap();
                writer
                    .write_all(format!("{tag} OK fetched\r\n").as_bytes())
                    .await
                    .unwrap();
            } else if upper.contains("LOGOUT") {
                writer.write_all(b"* BYE\r\n").await.unwrap();
                writer
                    .write_all(format!("{tag} OK bye\r\n").as_bytes())
                    .await
                    .unwrap();
                break;
            } else {
                writer
                    .write_all(format!("{tag} OK\r\n").as_bytes())
                    .await
                    .unwrap();
            }
        }
    });
    port
}

#[tokio::test]
async fn imap_reading_uses_peek_and_returns_plain_text() {
    let port = fake_imap().await;
    let ctx = ctx().await;
    let out = read(ctx, config(port, 1), json!({"limit":5}))
        .await
        .unwrap();
    assert!(out.contains("A useful message"), "{out}");
    assert!(out.contains("Hello"), "{out}");
}

#[tokio::test]
async fn mailbox_poll_baselines_and_does_not_report_old_uids() {
    let home = tempfile::tempdir().unwrap();
    signed_in(home.path());
    let first = poll_inbox(home.path(), &config(fake_imap().await, 1), None)
        .await
        .unwrap();
    assert_eq!(
        (first.uid_validity, first.next_uid, first.unread_uid),
        (45, 8, None)
    );
    let old = poll_inbox(home.path(), &config(fake_imap().await, 1), Some((45, 8)))
        .await
        .unwrap();
    assert_eq!(old.unread_uid, None);
    let new = poll_inbox(home.path(), &config(fake_imap().await, 1), Some((45, 7)))
        .await
        .unwrap();
    assert_eq!(new.unread_uid, Some(7));
    assert!(
        poll_inbox(home.path(), &config(fake_imap().await, 1), Some((46, 7)))
            .await
            .is_err()
    );
}
