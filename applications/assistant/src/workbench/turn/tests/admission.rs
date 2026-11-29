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
        .engine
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
        .execute(&server.engine.pool)
        .await
        .unwrap();
    let (sink, _) = EventSink::channel();
    let error = crate::workbench::run_turn(&server, params, RequestId::Number(1), &sink)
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
    sqlx::query("CREATE TRIGGER refuse_start BEFORE INSERT ON task_events WHEN NEW.kind='run_started' BEGIN SELECT RAISE(ABORT,'fixture start failure'); END").execute(&server.engine.pool).await.unwrap();
    let (sink, _) = EventSink::channel();
    let error = crate::workbench::run_turn(&server, params, RequestId::Number(1), &sink)
        .await
        .unwrap_err();
    assert!(
        error.message.contains("fixture start failure"),
        "{}",
        error.message
    );
    let task = server.engine.tasks.get("task").await.unwrap().unwrap();
    assert_eq!(task.status, TaskStatus::Pending);
    assert!(task.current_turn_id.is_none());
    assert_eq!(server.engine.runs.count_by_task("task").await.unwrap(), 0);
    assert_eq!(mock.received.lock().unwrap().len(), 0);
}

#[tokio::test]
async fn routing_is_charged_to_the_same_run_as_execution() {
    let (server, _, params) = task_with_auto_route().await;
    let (sink, _) = EventSink::channel();
    crate::workbench::run_turn(&server, params, RequestId::Number(1), &sink)
        .await
        .unwrap();
    let run = server
        .engine
        .runs
        .list_by_task("task", 1)
        .await
        .unwrap()
        .remove(0);
    let attributed: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT purpose,run_id FROM model_requests WHERE task_id='task' ORDER BY id",
    )
    .fetch_all(&server.engine.pool)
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
    server.host.settings.write().unwrap().max_concurrent_turns = 1;
    server.begin_turn("first", "a").unwrap();
    assert!(server.begin_turn("second", "b").is_err());
    server.host.settings.write().unwrap().max_concurrent_turns = 0;
    assert!(server.begin_turn("first", "b").is_err());
    assert_eq!(server.active_turns(Some("a")).len(), 1);
}

async fn admit_before_first_round(server: &Server, input: &str) -> jeeves_state::CheckpointRow {
    jeeves_state::admission::TaskRunAdmission {
        run_id: "original-run",
        turn_id: "original-turn",
        session_id: "fixture",
        task_id: "task",

        expected_status: TaskStatus::Pending,
        lease_owner: None,
        notify_requested: false,
        notify_target: None,
    }
    .commit(&server.engine.pool, "Summarize the prior request", input)
    .await
    .unwrap();
    server
        .engine
        .checkpoints
        .get("original-turn")
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn admission_checkpoint_recovers_the_original_input_and_session_history() {
    let (server, mock, _) = task_with_auto_route().await;
    server
        .engine
        .chat
        .append_exchange_for(
            "Keep ORCHID-203 in the answer",
            "Understood",
            "fixture",
            "test",
            None,
            None,
        )
        .await
        .unwrap();
    let row = admit_before_first_round(
        &server,
        r#"{"version":"1","cwd":null,"tier":"fast","attachments":null}"#,
    )
    .await;
    let (sink, _) = EventSink::channel();
    assert!(crate::workbench::resume::resume_turn(&server, &sink, row, None).await);
    let requests = mock.received.lock().unwrap().clone();
    assert!(!requests.is_empty());
    let transcript = serde_json::to_string(&requests[0].messages).unwrap();
    assert!(
        transcript.contains("ORCHID-203") && transcript.contains("Summarize the prior request"),
        "{transcript}"
    );
    assert_eq!(server.engine.runs.count_by_task("task").await.unwrap(), 1);
    let row = server
        .engine
        .checkpoints
        .get("original-turn")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.run_id.as_deref(), Some("original-run"));
    assert!(row.start_input_json.is_none());
}

#[tokio::test]
async fn an_unknown_start_input_version_preserves_evidence_for_review() {
    let (server, mock, _) = task_with_auto_route().await;
    let row = admit_before_first_round(&server, r#"{"version":"99"}"#).await;
    let (sink, _) = EventSink::channel();
    assert!(!crate::workbench::resume::resume_turn(&server, &sink, row, None).await);
    assert!(mock.received.lock().unwrap().is_empty());
    let row = server
        .engine
        .checkpoints
        .get("original-turn")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.status, "suspended");
    assert_eq!(row.start_input_json.as_deref(), Some(r#"{"version":"99"}"#));
    assert_eq!(
        server
            .engine
            .tasks
            .get("task")
            .await
            .unwrap()
            .unwrap()
            .status,
        TaskStatus::NeedsAttention
    );
}

#[tokio::test]
async fn replaced_attachment_never_reaches_the_model_after_restart() {
    let (server, mock, _) = task_with_auto_route().await;
    let home = server.settings().home;
    std::fs::write(home.join("clip.mp4"), b"original").unwrap();
    let mut input = crate::workbench::turn::initial::StartInput::new(
        None,
        None,
        Some(vec![jeeves_protocol::TurnAttachment {
            path: "clip.mp4".into(),
            media_type: Some("video/mp4".into()),
        }]),
    );
    input
        .pin_attachments(&server.settings().home)
        .await
        .unwrap();
    let row = admit_before_first_round(&server, &serde_json::to_string(&input).unwrap()).await;
    std::fs::write(home.join("clip.mp4"), b"different").unwrap();
    let (sink, _) = EventSink::channel();
    assert!(!crate::workbench::resume::resume_turn(&server, &sink, row, None).await);
    assert!(mock.received.lock().unwrap().is_empty());
    let task = server.engine.tasks.get("task").await.unwrap().unwrap();
    assert_eq!(task.status, TaskStatus::NeedsAttention);
    assert!(
        task.last_stop_reason
            .unwrap()
            .contains("attachments changed")
    );
}

#[tokio::test]
async fn pending_recovery_obtains_the_slot_freed_by_the_active_turn() {
    let (server, _, _) = task_with_auto_route().await;
    server.host.settings.write().unwrap().max_concurrent_turns = 1;
    for holder_session in ["other", "fixture"] {
        server.begin_turn("holder", holder_session).unwrap();
        let reservation = server.reserve_durable_turn("recovered", "fixture");
        tokio::pin!(reservation);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut reservation)
                .await
                .is_err()
        );
        server.finish_turn("holder");
        tokio::time::timeout(std::time::Duration::from_secs(2), reservation)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(server.active_turns(Some("fixture")).len(), 1);
        server.finish_turn("recovered");
    }
}

#[tokio::test]
async fn damaged_admission_never_converts_an_unstarted_read_to_a_strategy_checkpoint() {
    let (server, mock, _) = task_with_auto_route().await;
    let mut row = admit_before_first_round(&server, r#"{"version":"1"}"#).await;
    let evidence = r#"[{"role":"assistant","content":[{"type":"tool_use","id":"r","name":"read_file","input":{"path":"x"}}]}]"#;
    sqlx::query("UPDATE turn_checkpoints SET messages_json=? WHERE turn_id=?")
        .bind(evidence)
        .bind(&row.turn_id)
        .execute(&server.engine.pool)
        .await
        .unwrap();
    row.messages_json = evidence.to_owned();
    let (sink, _) = EventSink::channel();
    assert!(!crate::workbench::resume::resume_turn(&server, &sink, row, None).await);
    assert!(mock.received.lock().unwrap().is_empty());
    let kept = server
        .engine
        .checkpoints
        .get("original-turn")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.messages_json, evidence);
    assert!(kept.start_input_json.is_some());
    assert_eq!(kept.status, "suspended");
}

#[tokio::test]
async fn a_resume_decision_survives_restart_and_covers_only_observed_unknown_requests() {
    let (server, mock, _) = task_with_auto_route().await;
    let row = admit_before_first_round(&server, r#"{"version":"1"}"#).await;
    let interrupted = || {
        sqlx::query(
        "INSERT INTO model_requests(session_id,turn_id,task_id,run_id,purpose,provider,model,termination)
         VALUES('fixture','original-turn','task','original-run','routing','fixture','fixture','interrupted')"
    ).execute(&server.engine.pool)
    };
    interrupted().await.unwrap();
    let (sink, _) = EventSink::channel();
    assert!(!crate::workbench::resume::resume_turn(&server, &sink, row.clone(), None).await);
    let pauses = jeeves_state::human_pauses::HumanPauses::new(server.engine.pool.clone());
    pauses
        .resume_checkpoint("task", &row.turn_id, &row.messages_json, "[]")
        .await
        .unwrap();
    let input = || {
        crate::workbench::turn::initial::restore(
            &server,
            &row,
            row.start_input_json.as_deref().unwrap(),
            &[],
            None,
        )
    };
    assert!(input().await.is_ok());
    interrupted().await.unwrap();
    assert!(
        input()
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("unknown usage")
    );
    assert!(mock.received.lock().unwrap().is_empty());
}

#[tokio::test]
async fn changing_to_a_vision_model_can_continue_the_same_admitted_task() {
    let (server, mock, mut params) = task_with_auto_route().await;
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0";
    std::fs::write(server.settings().home.join("patch.png"), png).unwrap();
    params.tier = Some("fast".into());
    params.attachments = png_attachment("patch.png");
    let (sink, _) = EventSink::channel();
    let error = crate::workbench::run_turn(&server, params, RequestId::Number(1), &sink)
        .await
        .unwrap_err();
    assert!(error.message.contains("看不了图"));
    assert!(mock.received.lock().unwrap().is_empty());
    let task = server.engine.tasks.get("task").await.unwrap().unwrap();
    assert_eq!(task.status, TaskStatus::NeedsAttention);
    let run = server
        .engine
        .runs
        .list_by_task("task", 1)
        .await
        .unwrap()
        .remove(0);
    server.set_resolved(Some(Resolved {
        vision: true,
        ..server.resolved().unwrap()
    }));
    crate::workbench::task::resume(
        &server,
        &sink,
        jeeves_protocol::TaskActionParams {
            reason: None,
            task_id: "task".into(),
        },
    )
    .await
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(4), async {
        while server
            .engine
            .runs
            .get(&run.id)
            .await
            .unwrap()
            .unwrap()
            .status
            != "completed"
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(server.engine.runs.count_by_task("task").await.unwrap(), 1);
}
