use super::*;
use jeeves_state::{NewTask, TaskStatus};

async fn task_with_auto_route() -> (Server, Arc<Mock>, TurnStartParams) {
    let mock = Arc::new(Mock::new(vec![Mock::text("chat"), Mock::text("done")]));
    let server = server(mock.clone()).await;
    std::fs::write(
        server.settings().home.join("model-routes.json"),
        r#"{"mode":"auto","routes":{}}"#,
    )
    .unwrap();
    server
        .tasks
        .create(NewTask {
            id: "task",
            session_id: Some("fixture"),
            title: "check",
            acceptance_json: "[]",
            goal_condition: None,
            goal_draft: None,
            budget_json: "{}",
            max_rounds: 1,
            cwd: None,
            tier: None,
        })
        .await
        .unwrap();
    let params = TurnStartParams {
        session_id: Some("fixture".into()),
        message: " word".repeat(2500),
        ..Default::default()
    };
    (server, mock, params)
}

#[tokio::test]
async fn invalid_contract_stops_before_routing() {
    let (server, mock, params) = task_with_auto_route().await;
    sqlx::query("UPDATE agent_tasks SET acceptance_json='invalid'")
        .execute(&server.pool)
        .await
        .unwrap();
    let (sink, _) = EventSink::channel();
    let error = crate::run_turn(&server, params, RequestId::Number(1), &sink)
        .await
        .unwrap_err();
    assert!(
        error.message.contains("Task execution stopped"),
        "{}",
        error.message
    );
    assert_eq!(mock.received.lock().unwrap().len(), 0);
}

#[tokio::test]
async fn start_event_failure_rolls_back_admission_and_skips_the_provider() {
    let (server, mock, params) = task_with_auto_route().await;
    sqlx::query("CREATE TRIGGER refuse_start BEFORE INSERT ON task_events WHEN NEW.kind='run_started' BEGIN SELECT RAISE(ABORT,'fixture start failure'); END").execute(&server.pool).await.unwrap();
    let (sink, _) = EventSink::channel();
    let error = crate::run_turn(&server, params, RequestId::Number(1), &sink)
        .await
        .unwrap_err();
    assert!(
        error.message.contains("fixture start failure"),
        "{}",
        error.message
    );
    let task = server.tasks.get("task").await.unwrap().unwrap();
    assert_eq!(task.status, TaskStatus::Pending);
    assert!(task.current_turn_id.is_none());
    assert_eq!(server.runs.count_by_task("task").await.unwrap(), 0);
    assert_eq!(mock.received.lock().unwrap().len(), 0);
}

#[tokio::test]
async fn routing_is_charged_to_the_same_run_as_execution() {
    let (server, _, params) = task_with_auto_route().await;
    let (sink, _) = EventSink::channel();
    crate::run_turn(&server, params, RequestId::Number(1), &sink)
        .await
        .unwrap();
    let run = server.runs.list_by_task("task", 1).await.unwrap().remove(0);
    let attributed: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT purpose,run_id FROM model_requests WHERE task_id='task' ORDER BY id",
    )
    .fetch_all(&server.pool)
    .await
    .unwrap();
    assert!(attributed.iter().any(|(purpose, _)| purpose == "routing"));
    assert!(attributed.iter().any(|(purpose, _)| purpose == "execution"));
    assert!(
        attributed
            .iter()
            .all(|(_, id)| id.as_ref() == Some(&run.id)),
        "{attributed:?}"
    );
}

#[tokio::test]
async fn reserving_a_slot_rejects_excess_work_and_colliding_turn_ids() {
    let server = server(Arc::new(Mock::new(vec![]))).await;
    server.settings.write().unwrap().max_concurrent_turns = 1;
    server.begin_turn("first", "a").unwrap();
    assert!(server.begin_turn("second", "b").is_err());
    server.settings.write().unwrap().max_concurrent_turns = 0;
    assert!(server.begin_turn("first", "b").is_err());
    assert_eq!(server.active_turns(Some("a")).len(), 1);
}
