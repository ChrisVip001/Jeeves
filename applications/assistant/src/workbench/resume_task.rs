//! Recovery age rules are tested with checkpoints written through the workbench.
use crate::workbench::Server;
use jeeves_runtime::restore::expire_stale;
use jeeves_state::{CheckpointRow, TaskStatus};

async fn fixture(budget: &str) -> (Server, CheckpointRow) {
    let dir = tempfile::tempdir().unwrap();
    let pool = jeeves_state::open(&dir.path().join("state.db"))
        .await
        .unwrap();
    let server = Server::boot(
        pool,
        jeeves_config::Settings {
            home: dir.path().into(),
            ..Default::default()
        },
    )
    .await;
    let _ = dir.keep();
    server
        .engine
        .tasks
        .create(jeeves_state::NewTask {
            id: "t1",
            session_id: None,
            title: "overnight",
            goal_condition: None,
            goal_draft: None,
            acceptance_json: "[]",
            budget_json: budget,
            cwd: None,
            max_rounds: 5,
            tier: None,
        })
        .await
        .unwrap();
    server
        .engine
        .runs
        .start("turn1#1", "t1", None, Some("turn1"))
        .await
        .unwrap();
    server
        .engine
        .checkpoints
        .save("turn1", "s", "go", "[]", 1, "{}", Some("turn1#1"))
        .await
        .unwrap();
    let row = server
        .engine
        .checkpoints
        .get("turn1")
        .await
        .unwrap()
        .unwrap();
    (server, row)
}

#[tokio::test]
async fn a_budgeted_open_task_is_exempt() {
    let (server, row) = fixture(r#"{"tokens":100000}"#).await;
    assert!(!expire_stale(&server.engine.pool, &row).await.unwrap());
}

#[tokio::test]
async fn no_budget_or_a_closed_task_expires() {
    let (server, row) = fixture("{}").await;
    assert!(
        expire_stale(&server.engine.pool, &row).await.unwrap(),
        "no budget"
    );
    let (server, row) = fixture(r#"{"tokens":100000}"#).await;
    server
        .engine
        .tasks
        .finish("t1", TaskStatus::Cancelled)
        .await
        .unwrap();
    assert!(
        expire_stale(&server.engine.pool, &row).await.unwrap(),
        "cancelled"
    );
}
