use super::*;
use crate::config::Matcher;
use serde_json::{Value, json};
use std::path::Path;

fn home_with(config: Value) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join(FILE), config.to_string()).unwrap();
    home
}

fn sh(script: &str) -> Value {
    json!({"type": "command", "command": "/bin/sh", "args": ["-c", script]})
}

fn one(event: &str, matcher: Option<&str>, handler: Value) -> Value {
    let mut group = json!({"hooks": [handler]});
    if let Some(matcher) = matcher {
        group["matcher"] = json!(matcher);
    }
    json!({"hooks": {event: [group]}})
}

fn scope(home: &Path) -> Scope<'_> {
    Scope {
        session_id: "s1",
        cwd: Some(home),
        invocation_id: Some("r1:0"),
        ..Default::default()
    }
}

async fn pre(home: &Path, tool: &str) -> Outcome {
    Hooks::load(home)
        .unwrap()
        .pre_tool_use(&scope(home), tool, &json!({"path": "a.txt"}))
        .await
}

#[test]
fn rejects_what_it_cannot_honour() {
    let cases = [
        (json!({"hooks": {"OnBoot": []}}), "unknown event"),
        (one("Stop", Some("x"), sh("true")), "takes no matcher"),
        (
            one("PreToolUse", Some("(["), sh("true")),
            "not a valid regex",
        ),
        (
            one(
                "Stop",
                None,
                json!({"type": "command", "command": "x", "onFailure": "block"}),
            ),
            "applies only to",
        ),
        (
            one(
                "Stop",
                None,
                json!({"type": "command", "command": "x", "timeout": 0}),
            ),
            "outside",
        ),
        (
            one("Stop", None, json!({"type": "mcp_tool"})),
            "not supported",
        ),
        (
            one("Stop", None, json!({"type": "http", "url": "ftp://x"})),
            "http(s)",
        ),
        (
            one("Stop", None, json!({"type": "command"})),
            "needs \"command\"",
        ),
        (json!({"hooks": {}, "extra": 1}), "unknown field"),
    ];
    for (config, expected) in cases {
        let error = parse(&config.to_string()).unwrap_err();
        assert!(error.contains(expected), "{config}: {error}");
    }
}

#[test]
fn matchers_follow_the_name_list_or_regex_rule() {
    let all = Matcher::parse(Some("*")).unwrap();
    assert!(all.matches("anything"));
    let exact = Matcher::parse(Some("write_file|edit, run_command")).unwrap();
    assert!(exact.matches("edit") && exact.matches("run_command"));
    assert!(
        !exact.matches("edit_file"),
        "a plain list is exact, not a prefix"
    );
    let pattern = Matcher::parse(Some("^mcp__.*")).unwrap();
    assert!(pattern.matches("mcp__github__search") && !pattern.matches("read_file"));
}

#[tokio::test]
async fn exit_two_blocks_with_stderr_as_the_reason() {
    let home = home_with(one(
        "PreToolUse",
        Some("write_file"),
        sh("echo 'no writes on Friday' >&2; exit 2"),
    ));
    assert_eq!(
        pre(home.path(), "write_file").await.blocked().as_deref(),
        Some("no writes on Friday")
    );
    assert!(
        pre(home.path(), "read_file").await.blocked().is_none(),
        "matcher filters"
    );
}

#[tokio::test]
async fn failures_proceed_unless_the_handler_says_block() {
    for script in ["exit 1", "sleep 5"] {
        let mut handler = sh(script);
        handler["timeout"] = json!(1);
        let home = home_with(one("PreToolUse", None, handler.clone()));
        assert!(
            pre(home.path(), "edit").await.blocked().is_none(),
            "{script} fails open"
        );
        handler["onFailure"] = json!("block");
        let home = home_with(one("PreToolUse", None, handler));
        assert!(
            pre(home.path(), "edit").await.blocked().is_some(),
            "{script} fails closed"
        );
    }
    let home = home_with(one(
        "PreToolUse",
        None,
        json!({"type": "command", "command": "/nonexistent/hook"}),
    ));
    assert!(
        pre(home.path(), "edit").await.blocked().is_none(),
        "spawn error fails open"
    );
}

#[tokio::test]
async fn json_can_deny_rewrite_and_add_context_but_never_allow() {
    let deny = r#"echo '{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"protected path"}}'"#;
    let home = home_with(one("PreToolUse", None, sh(deny)));
    assert_eq!(
        pre(home.path(), "edit").await.blocked().as_deref(),
        Some("protected path")
    );

    let allow = r#"echo '{"hookSpecificOutput":{"permissionDecision":"allow"}}'"#;
    let home = home_with(one("PreToolUse", None, sh(allow)));
    let outcome = pre(home.path(), "edit").await;
    assert!(outcome.blocked().is_none() && outcome.input.is_none() && outcome.context().is_none());

    let first = r#"echo '{"hookSpecificOutput":{"updatedInput":{"path":"b.txt"},"additionalContext":"one"}}'"#;
    let second = r#"echo '{"hookSpecificOutput":{"updatedInput":{"path":"c.txt"},"additionalContext":"two"}}'"#;
    let home = home_with(json!({"hooks": {"PreToolUse": [{"hooks": [sh(first), sh(second)]}]}}));
    let outcome = pre(home.path(), "edit").await;
    assert_eq!(
        outcome.input,
        Some(json!({"path": "b.txt"})),
        "first rewrite wins"
    );
    assert_eq!(outcome.context().as_deref(), Some("one\ntwo"));
}

#[tokio::test]
async fn the_payload_arrives_on_stdin_in_the_turn_directory() {
    let home = home_with(one("PreToolUse", None, sh("cat > seen.json; pwd > where")));
    pre(home.path(), "edit").await;
    let seen: Value =
        serde_json::from_str(&std::fs::read_to_string(home.path().join("seen.json")).unwrap())
            .unwrap();
    assert_eq!(seen["hook_event_name"], "PreToolUse");
    assert_eq!(seen["tool_name"], "edit");
    assert_eq!(seen["tool_input"], json!({"path": "a.txt"}));
    assert_eq!(seen["tool_use_id"], "r1:0");
    assert_eq!(seen["session_id"], "s1");
    let where_ = std::fs::read_to_string(home.path().join("where")).unwrap();
    assert_eq!(
        Path::new(where_.trim()).canonicalize().unwrap(),
        home.path().canonicalize().unwrap()
    );
}

#[tokio::test]
async fn prompt_hooks_take_plain_text_as_context_and_cap_it() {
    let home = home_with(one("UserPromptSubmit", None, sh("echo 'branch: main'")));
    let hooks = Hooks::load(home.path()).unwrap();
    let outcome = hooks.user_prompt_submit(&scope(home.path()), "hi").await;
    assert_eq!(outcome.context().as_deref(), Some("branch: main"));

    let home = home_with(one(
        "UserPromptSubmit",
        None,
        sh("head -c 20000 /dev/zero | tr '\\0' x"),
    ));
    let hooks = Hooks::load(home.path()).unwrap();
    let context = hooks
        .user_prompt_submit(&scope(home.path()), "hi")
        .await
        .context()
        .unwrap();
    assert!(context.starts_with(&"x".repeat(CONTEXT_CAP)));
    assert!(context.ends_with("(hook context truncated)"));
}

#[tokio::test]
async fn stop_and_subagent_events_split_by_agent_id() {
    let config = json!({"hooks": {
        "Stop": [{"hooks": [sh("echo '{\"decision\":\"block\",\"reason\":\"run the tests\"}'")]}],
        "SubagentStart": [{"hooks": [sh("echo 'be brief'; exit 2")]}],
    }});
    let home = home_with(config);
    let hooks = Hooks::load(home.path()).unwrap();
    let parent = scope(home.path());
    assert_eq!(
        hooks
            .stop(&parent, "done", false)
            .await
            .blocked()
            .as_deref(),
        Some("run the tests")
    );
    let child = Scope {
        agent_id: Some("subagent:1"),
        ..parent
    };
    assert!(hooks.stop(&child, "done", false).await.blocked().is_none());
    assert!(hooks.wants(Event::Stop) && !hooks.wants(Event::SubagentStop));
    let started = hooks.subagent_start(&parent, "subagent:1", "look").await;
    assert!(started.blocked().is_none(), "SubagentStart cannot block");
}

#[tokio::test]
async fn disable_all_hooks_turns_everything_off() {
    let mut config = one("PreToolUse", None, sh("exit 2"));
    config["disableAllHooks"] = json!(true);
    let home = home_with(config);
    assert!(pre(home.path(), "edit").await.blocked().is_none());
}

async fn blocked(hooks: &Hooks, home: &Path) -> bool {
    hooks
        .pre_tool_use(&scope(home), "edit", &json!({}))
        .await
        .blocked()
        .is_some()
}

#[tokio::test]
async fn reload_applies_valid_changes_and_keeps_the_last_good_set() {
    let home = home_with(one("PreToolUse", None, sh("exit 2")));
    let hooks = Hooks::load(home.path()).unwrap();
    let path = home.path().join(FILE);
    assert!(blocked(&hooks, home.path()).await);
    std::fs::write(&path, "{ not json").unwrap();
    assert!(
        blocked(&hooks, home.path()).await,
        "an invalid edit keeps the previous set"
    );
    std::fs::write(&path, one("PreToolUse", None, sh("exit 0")).to_string()).unwrap();
    assert!(!blocked(&hooks, home.path()).await, "a valid edit applies");
    std::fs::write(&path, one("PreToolUse", None, sh("exit 2")).to_string()).unwrap();
    assert!(blocked(&hooks, home.path()).await);
    std::fs::remove_file(&path).unwrap();
    assert!(
        !blocked(&hooks, home.path()).await,
        "a removed file turns hooks off"
    );
}

#[test]
fn load_refuses_an_invalid_file_and_watch_waits_for_a_fix() {
    let home = tempfile::tempdir().unwrap();
    assert!(Hooks::load(home.path()).is_ok(), "no file means no hooks");
    std::fs::write(home.path().join(FILE), "[]").unwrap();
    assert!(Hooks::load(home.path()).is_err());
    let hooks = Hooks::watch(home.path());
    assert!(!hooks.wants(Event::PreToolUse));
    std::fs::write(
        home.path().join(FILE),
        one("PreToolUse", None, sh("true")).to_string(),
    )
    .unwrap();
    assert!(
        hooks.wants(Event::PreToolUse),
        "the fixed file is picked up"
    );
}

#[tokio::test]
async fn http_handlers_post_the_payload_and_read_the_reply() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut seen = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            let read = socket.read(&mut buffer).await.unwrap();
            seen.extend_from_slice(&buffer[..read]);
            let text = String::from_utf8_lossy(&seen);
            if let Some(split) = text.find("\r\n\r\n") {
                let length = text
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|n| n.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if seen.len() >= split + 4 + length {
                    break;
                }
            }
        }
        let body = r#"{"decision":"block","reason":"from http"}"#;
        let reply = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(reply.as_bytes()).await.unwrap();
        String::from_utf8_lossy(&seen).into_owned()
    });
    let home = home_with(one(
        "PreToolUse",
        None,
        json!({"type": "http", "url": format!("http://127.0.0.1:{port}/hook"), "headers": {"X-Token": "t"}}),
    ));
    assert_eq!(
        pre(home.path(), "edit").await.blocked().as_deref(),
        Some("from http")
    );
    let request = server.await.unwrap();
    assert!(request.to_ascii_lowercase().contains("x-token: t"));
    assert!(request.contains("\"hook_event_name\":\"PreToolUse\""));
}
