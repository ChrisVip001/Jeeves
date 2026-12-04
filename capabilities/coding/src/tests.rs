use super::*;
use jeeves_tools::ToolCtx;
use serde_json::Value;
async fn ctx() -> ToolCtx {
    let dir = tempfile::tempdir().expect("temp dir");
    let home = dir.path().to_path_buf();
    let pool = jeeves_state::open(&home.join("state.db"))
        .await
        .expect("open the store");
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
        turn_limits: std::sync::Arc::new(jeeves_tools::TurnLimits::default()),
        session_id: "test".to_string(),
        facts: jeeves_state::Facts::new(pool.clone()),
        episodes: jeeves_state::Episodes::new(pool.clone()),
        chat: jeeves_state::Chat::new(pool.clone()),
        home,
        on_delta: None,
        tenant_memory: false,
        delegation_tools: None,
        web_receipt: None,
    }
}

async fn run(registry: &ToolRegistry, ctx: &ToolCtx, name: &str, args: Value) -> String {
    registry.execute(ctx.clone(), name, args).await
}

#[tokio::test]
async fn code_navigation_finds_definitions_and_bounds_map() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("main.rs"),
        format!(
            "pub fn needle() {{}}\n{}fn late_symbol() {{}}\nfn _() {{}}\n",
            "fn other() {}\n".repeat(300)
        ),
    )
    .unwrap();
    std::fs::write(dir.path().join("note.txt"), "needle is mentioned here\n").unwrap();
    let mut ctx = ctx().await;
    ctx.cwd = Some(dir.path().into());
    let mut registry = ToolRegistry::new();
    registry.register(find_symbol_tool());
    registry.register(repo_map_tool());
    let found = run(&registry, &ctx, "find_symbol", json!({"symbol":"needle"})).await;
    assert!(found.contains("main.rs:1:"), "{found}");
    assert!(!found.contains("note.txt"), "{found}");
    let late = run(
        &registry,
        &ctx,
        "find_symbol",
        json!({"symbol":"late_symbol"}),
    )
    .await;
    assert!(late.contains("main.rs:302:"), "{late}");
    let underscore = run(&registry, &ctx, "find_symbol", json!({"symbol":"_"})).await;
    assert!(underscore.contains("main.rs:303:"), "{underscore}");
    let long_name = "a".repeat(300);
    std::fs::write(
        dir.path().join("long.rs"),
        format!("fn {long_name}() {{}}\n"),
    )
    .unwrap();
    let long = run(&registry, &ctx, "find_symbol", json!({"symbol":long_name})).await;
    assert!(long.contains("long.rs:1:"), "{long}");
    let map = run(&registry, &ctx, "repo_map", json!({})).await;
    assert!(map.contains("Stopped"), "{map}");
    assert!(map.len() < 50000);
}
