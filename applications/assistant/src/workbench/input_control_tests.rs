use super::input_wake_tests::{fixture, rpc, wait_status};
use serde_json::json;

#[tokio::test]
async fn an_expiry_observation_cannot_replace_a_later_human_pause() {
    let (_home, server, _model) = fixture().await;
    rpc(
        &server,
        "task/start",
        json!({"taskId":"input-task","message":"Prepare the report"}),
    )
    .await
    .unwrap();
    wait_status(&server, jeeves_state::TaskStatus::Suspended).await;
    let wait = jeeves_state::external_waits::ExternalWaits::new(server.engine.pool.clone())
        .waiting("input-task")
        .await
        .unwrap()
        .unwrap();
    rpc(
        &server,
        "task/suspend",
        json!({"taskId":"input-task","reason":jeeves_state::external_waits::INPUT_WAIT_REASON}),
    )
    .await
    .unwrap();
    assert!(matches!(
        crate::workbench::wake::Wake::Input(wait)
            .poll(&server.engine.pool, false)
            .await
            .unwrap(),
        jeeves_runtime::waits::Poll::Inactive
    ));
    assert_eq!(
        server
            .engine
            .tasks
            .get("input-task")
            .await
            .unwrap()
            .unwrap()
            .status,
        jeeves_state::TaskStatus::Suspended
    );
}

#[tokio::test]
async fn failed_human_pause_does_not_orphan_an_input_wait() {
    let (_home, server, _model) = fixture().await;
    rpc(
        &server,
        "task/start",
        json!({"taskId":"input-task","message":"Prepare the report"}),
    )
    .await
    .unwrap();
    wait_status(&server, jeeves_state::TaskStatus::Suspended).await;
    let rows = jeeves_state::external_waits::ExternalWaits::new(server.engine.pool.clone());
    let wait = rows.waiting("input-task").await.unwrap().unwrap();
    sqlx::query("CREATE TRIGGER fail_input_pause BEFORE INSERT ON task_pause_fences BEGIN SELECT RAISE(FAIL,'injected input pause failure'); END").execute(&server.engine.pool).await.unwrap();
    assert!(
        rpc(&server, "task/suspend", json!({"taskId":"input-task"}))
            .await
            .is_err()
    );
    assert_eq!(
        rows.waiting("input-task").await.unwrap().unwrap().state,
        "waiting"
    );
    assert_eq!(
        server
            .engine
            .checkpoints
            .get(&wait.turn_id)
            .await
            .unwrap()
            .unwrap()
            .status,
        "waiting_input"
    );
    assert!(
        !jeeves_state::human_pauses::HumanPauses::new(server.engine.pool.clone())
            .is_paused("input-task")
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn failed_verification_persistence_cannot_advertise_task_completion() {
    let (home, server, _model) = fixture().await;
    std::fs::write(home.path().join("approved.txt"), "Approved figures: 42").unwrap();
    sqlx::query("DELETE FROM task_input_conditions WHERE task_id='input-task'")
        .execute(&server.engine.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE agent_tasks SET cwd=?,acceptance_json=? WHERE id='input-task'")
        .bind(home.path().display().to_string())
        .bind(json!([{"kind":"fileExists","path":"approved.txt"}]).to_string())
        .execute(&server.engine.pool)
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER fail_verification BEFORE UPDATE OF checks_json ON agent_tasks BEGIN SELECT RAISE(FAIL,'injected verification persistence failure'); END").execute(&server.engine.pool).await.unwrap();
    rpc(
        &server,
        "task/start",
        json!({"taskId":"input-task","message":"Verify the approved file"}),
    )
    .await
    .unwrap();
    let status = tokio::time::timeout(std::time::Duration::from_secs(8), async {
        loop {
            let status = server
                .engine
                .tasks
                .get("input-task")
                .await
                .unwrap()
                .unwrap()
                .status;
            if matches!(
                status,
                jeeves_state::TaskStatus::Done
                    | jeeves_state::TaskStatus::NeedsAttention
                    | jeeves_state::TaskStatus::Failed
            ) {
                break status;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(status, jeeves_state::TaskStatus::NeedsAttention);
}
