use super::*;

#[tokio::test]
async fn deterministic_owner_answer_replays_without_a_model() {
    let (_home, server, model) = setup().await;
    server.set_resolved(None);
    sqlx::query("INSERT INTO agent_tasks(id,title,status,session_id) VALUES('owner-task','Review','running',?)")
        .bind(MAIN_SESSION).execute(&server.engine.pool).await.unwrap();
    server
        .engine
        .runs
        .start(
            "owner-run",
            "owner-task",
            Some("worker"),
            Some("approve-turn"),
        )
        .await
        .unwrap();
    server
        .host
        .permissions
        .bind_task("worker", MAIN_SESSION)
        .unwrap();
    server.begin_turn("approve-turn", "worker").unwrap();
    let (sink, mut frames) = EventSink::channel();
    let broker = server
        .approval_bridge_forced("approve-turn", &sink)
        .unwrap();
    let waiting = broker.request(jeeves_tools::approval::ApprovalRequest {
        tool: "write_file".into(),
        args_preview: "report.txt".into(),
        reason: "Review this write".into(),
        timeout_secs: 120,
        remember: None,
        action: None,
    });
    let Some(Frame::Notification(ServerNotification::ApprovalRequested(ask))) = frames.recv().await
    else {
        panic!("missing approval")
    };
    let command = format!("批准 {} v{}", ask.request_id, ask.version);
    let first = send(&server, &command, "owner-reply", None).await.unwrap();
    assert_eq!(
        waiting.await,
        jeeves_tools::approval::ApprovalOutcome::Approved
    );
    let replay = send(&server, &command, "owner-reply", None).await.unwrap();
    assert_eq!(
        serde_json::to_value(first).unwrap(),
        serde_json::to_value(replay).unwrap()
    );
    assert!(model.calls.lock().unwrap().is_empty());
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT meta FROM chat_log WHERE role='assistant' AND source='interaction'",
    )
    .fetch_all(&server.engine.pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 1);
    let meta: serde_json::Value = serde_json::from_str(&rows[0]).unwrap();
    assert!(meta["model"].is_null() && meta["provider"].is_null());
}

#[tokio::test]
async fn a_failed_interaction_receipt_cannot_publish_half_an_exchange() {
    for (key, message) in [("ack", "批准 ap-expired v1"), ("model", "你好")] {
        let (_home, server, _) = setup().await;
        sqlx::query("CREATE TRIGGER stop_receipt BEFORE UPDATE OF state ON interaction_receipts WHEN NEW.state='completed' BEGIN SELECT RAISE(ABORT,'injected receipt failure'); END")
            .execute(&server.engine.pool).await.unwrap();
        assert!(send(&server, message, key, None).await.is_err());
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_log WHERE session_id=?")
            .bind(MAIN_SESSION)
            .fetch_one(&server.engine.pool)
            .await
            .unwrap();
        assert_eq!(
            count, 0,
            "{key}: history is visible before its durable receipt"
        );
    }
}

#[tokio::test]
async fn a_partial_delegation_reports_only_the_committed_task() {
    let (_home, server, _) = setup().await;
    sqlx::query("CREATE TRIGGER reject_beta BEFORE INSERT ON agent_tasks WHEN NEW.title='beta' BEGIN SELECT RAISE(ABORT,'injected second handoff failure'); END")
        .execute(&server.engine.pool).await.unwrap();
    let request = "生成alpha；生成beta";
    let events = send(&server, request, "partial-batch", None).await.unwrap();
    let tasks: Vec<String> = sqlx::query_scalar(
        "SELECT task_id FROM conversation_handoffs WHERE message_id='partial-batch'",
    )
    .fetch_all(&server.engine.pool)
    .await
    .unwrap();
    assert_eq!(tasks.len(), 1);
    let done = events
        .iter()
        .find_map(|event| match event {
            ServerNotification::TurnCompleted(event)
                if event.turn_id == "interaction-partial-batch" =>
            {
                Some(event)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(done.meta.started_tasks, tasks);
    let replay = send(&server, request, "partial-batch", None).await.unwrap();
    assert!(replay.iter().any(|event| matches!(event,ServerNotification::TurnCompleted(event) if event.meta.started_tasks==tasks)));
}
