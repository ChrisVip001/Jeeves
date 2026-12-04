//! Browser and executor-control behaviour seen through the JSON-RPC host.
use crate::input_wake_tests::{fixture, rpc};
use jeeves_computer_use::browser::store;
use jeeves_protocol::BrowserProviderKind;
use serde_json::json;

async fn task(pool: &sqlx::SqlitePool, id: &str) {
    jeeves_state::Tasks::new(pool.clone())
        .create(jeeves_state::NewTask {
            id,
            session_id: None,
            title: "fixture",
            goal_condition: None,
            goal_draft: None,
            acceptance_json: "[]",
            budget_json: "{}",
            cwd: None,
            max_rounds: 1,
            tier: None,
        })
        .await
        .unwrap();
}

async fn session_in(pool: &sqlx::SqlitePool, id: &str, status: &str) {
    let mut row = store::create(
        pool,
        id,
        "owner",
        &["https://example.com".into()],
        "https://example.com/inbox?token=secret",
        None,
        BrowserProviderKind::Local,
    )
    .await
    .unwrap();
    row.status = status.into();
    store::update(pool, &row, row.generation).await.unwrap();
}

#[tokio::test]
async fn emergency_stop_fences_every_browser_until_manual_release() {
    let (_home, server, _) = fixture().await;
    for id in ["phone-task", "mac-task"] {
        task(&server.engine.pool, id).await;
        session_in(&server.engine.pool, id, "agent").await;
    }
    let stopped = rpc(&server, "executor/stop", json!({})).await.unwrap();
    assert_eq!(stopped["stopped"], true);
    assert_eq!(
        rpc(&server, "executor/stop", json!({})).await.unwrap(),
        stopped
    );
    for id in ["phone-task", "mac-task"] {
        let row = store::get(&server.engine.pool, id).await.unwrap().unwrap();
        assert_eq!(row.status, "needsAttention");
        assert!(store::is_held(&server.engine.pool, id).await.unwrap());
    }
    assert!(
        rpc(&server, "executor/release", json!({"expectedGeneration":0}))
            .await
            .is_err()
    );
    let released = rpc(
        &server,
        "executor/release",
        json!({"expectedGeneration":stopped["generation"]}),
    )
    .await
    .unwrap();
    assert_eq!(released["stopped"], false);
    assert!(
        store::is_held(&server.engine.pool, "phone-task")
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn a_failed_stop_transaction_blocks_launch_and_release_until_retried() {
    let (_home, server, _) = fixture().await;
    task(&server.engine.pool, "storage-error").await;
    session_in(&server.engine.pool, "storage-error", "agent").await;
    sqlx::query("CREATE TRIGGER reject_hold BEFORE INSERT ON computer_use_browser_holds BEGIN SELECT RAISE(ABORT,'fixture write failure'); END")
        .execute(&server.engine.pool).await.unwrap();
    assert!(
        rpc(&server, "executor/stop", json!({}))
            .await
            .unwrap_err()
            .contains("fixture write failure")
    );
    assert!(rpc(&server, "executor/control", json!({})).await.is_err());
    assert!(
        rpc(&server, "executor/release", json!({"expectedGeneration":0}))
            .await
            .is_err()
    );
    assert!(
        rpc(
            &server,
            "browser/start",
            json!({"taskId":"storage-error","url":"https://example.com"})
        )
        .await
        .unwrap_err()
        .contains("Executors are stopped")
    );
    sqlx::query("DROP TRIGGER reject_hold")
        .execute(&server.engine.pool)
        .await
        .unwrap();
    let stopped = rpc(&server, "executor/stop", json!({})).await.unwrap();
    assert_eq!(stopped["generation"], 1);
    assert!(
        store::is_held(&server.engine.pool, "storage-error")
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn remote_browser_input_requires_a_live_task_browser() {
    let (_home, server, _) = fixture().await;
    let error = rpc(&server,"browser/input",json!({
        "taskId":"missing","generation":1,"frameId":"expired","input":{"kind":"click","x":10,"y":10}
    })).await.unwrap_err();
    assert!(error.contains("open this task's browser"), "{error}");
}
