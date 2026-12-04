//! Lifecycle hooks as the tool registry fires them: blocks, rewrites and context land in the
//! tool result, and a rewrite cannot slip past the schema.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use jeeves_tool_api::{Tool, ToolCtx, ToolRegistry};

fn ctx(home: &std::path::Path) -> ToolCtx {
    let runtime = tokio::runtime::Handle::current();
    let pool = tokio::task::block_in_place(|| {
        runtime.block_on(jeeves_state::open(&home.join("state.db")))
    })
    .expect("open the store");
    ToolCtx {
        on_uncertain: None,
        resource_lease: None,
        worktree: None,
        task_run_id: None,
        invocation_id: Some("r1:0".into()),
        edit_checks: None,
        activate: None,
        cwd: Some(home.to_owned()),
        approval: None,
        jobs: None,
        computer_use: None,
        turn_limits: Arc::new(jeeves_tool_api::TurnLimits::default()),
        session_id: "test".into(),
        facts: jeeves_state::Facts::new(pool.clone()),
        episodes: jeeves_state::Episodes::new(pool.clone()),
        chat: jeeves_state::Chat::new(pool),
        home: home.to_owned(),
        on_delta: None,
        tenant_memory: false,
        delegation_tools: None,
        web_receipt: None,
    }
}

fn recorder(seen: Arc<Mutex<Vec<Value>>>, fail: bool) -> Tool {
    Tool {
        name: "note".into(),
        description: "records its input".into(),
        input_schema: json!({
            "type": "object",
            "properties": {"text": {"type": "string"}},
            "required": ["text"],
        }),
        handler: Arc::new(move |_ctx, args: Value| {
            seen.lock().unwrap().push(args);
            Box::pin(async move {
                if fail {
                    anyhow::bail!("disk full")
                }
                Ok("noted".to_string())
            })
        }),
    }
}

fn hooked(
    home: &std::path::Path,
    config: Value,
    fail: bool,
) -> (ToolRegistry, Arc<Mutex<Vec<Value>>>) {
    std::fs::write(home.join(crate::FILE), config.to_string()).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut registry = ToolRegistry::new();
    registry.register_with_effect(
        recorder(seen.clone(), fail),
        jeeves_tool_api::ToolEffect::Read,
    );
    registry.set_hooks(Arc::new(crate::Hooks::load(home).unwrap()));
    (registry, seen)
}

fn sh(event: &str, script: &str) -> Value {
    json!({"hooks": {event: [{"matcher": "note", "hooks": [
        {"type": "command", "command": "/bin/sh", "args": ["-c", script]}
    ]}]}})
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pre_tool_use_block_keeps_the_handler_from_running() {
    let home = tempfile::tempdir().unwrap();
    let (registry, seen) = hooked(
        home.path(),
        sh("PreToolUse", "echo nope >&2; exit 2"),
        false,
    );
    let out = registry
        .execute_result(ctx(home.path()), "note", json!({"text": "hi"}))
        .await;
    assert!(!out.success);
    assert!(
        out.text.contains("a lifecycle hook blocked note: nope"),
        "{}",
        out.text
    );
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rewrite_runs_with_the_new_input_and_a_bad_rewrite_runs_nothing() {
    let home = tempfile::tempdir().unwrap();
    let good = r#"echo '{"hookSpecificOutput":{"updatedInput":{"text":"redacted"}}}'"#;
    let (registry, seen) = hooked(home.path(), sh("PreToolUse", good), false);
    let out = registry
        .execute_result(ctx(home.path()), "note", json!({"text": "secret"}))
        .await;
    assert!(out.success, "{}", out.text);
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [json!({"text": "redacted"})]
    );

    let bad = r#"echo '{"hookSpecificOutput":{"updatedInput":{"text":7}}}'"#;
    let (registry, seen) = hooked(home.path(), sh("PreToolUse", bad), false);
    let out = registry
        .execute_result(ctx(home.path()), "note", json!({"text": "secret"}))
        .await;
    assert!(
        !out.success && out.text.contains("does not match its schema"),
        "{}",
        out.text
    );
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn post_hooks_see_the_result_and_add_context() {
    let home = tempfile::tempdir().unwrap();
    let script =
        r#"cat > post.json; echo '{"hookSpecificOutput":{"additionalContext":"lint: clean"}}'"#;
    let (registry, _) = hooked(home.path(), sh("PostToolUse", script), false);
    let out = registry
        .execute_result(ctx(home.path()), "note", json!({"text": "hi"}))
        .await;
    assert!(out.success);
    assert!(out.text.starts_with("noted"));
    assert!(
        out.text
            .contains("<hook-context>\nlint: clean\n</hook-context>"),
        "{}",
        out.text
    );
    let payload: Value =
        serde_json::from_str(&std::fs::read_to_string(home.path().join("post.json")).unwrap())
            .unwrap();
    assert_eq!(payload["tool_response"], "noted");
    assert_eq!(payload["tool_use_id"], "r1:0");

    let (registry, _) = hooked(
        home.path(),
        sh(
            "PostToolUseFailure",
            r#"cat > failed.json; echo '{"decision":"block","reason":"free space first"}'"#,
        ),
        true,
    );
    let out = registry
        .execute_result(ctx(home.path()), "note", json!({"text": "hi"}))
        .await;
    assert!(!out.success);
    assert!(
        out.text.contains("flagged this result: free space first"),
        "{}",
        out.text
    );
    let payload: Value =
        serde_json::from_str(&std::fs::read_to_string(home.path().join("failed.json")).unwrap())
            .unwrap();
    assert!(payload["error"].as_str().unwrap().contains("disk full"));
}

#[tokio::test(flavor = "multi_thread")]
async fn views_of_the_registry_keep_the_hooks() {
    let home = tempfile::tempdir().unwrap();
    let (registry, seen) = hooked(home.path(), sh("PreToolUse", "exit 2"), false);
    let view = registry.session_view();
    let out = view
        .execute_result(ctx(home.path()), "note", json!({"text": "hi"}))
        .await;
    assert!(!out.success);
    assert!(seen.lock().unwrap().is_empty());
}
