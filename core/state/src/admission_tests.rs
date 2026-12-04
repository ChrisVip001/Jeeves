use crate::{
    Checkpoints, NewTask, Runs, TaskStatus, Tasks, admission::TaskRunAdmission,
    dispatch::TaskDispatch,
};

async fn fixture() -> (tempfile::TempDir, sqlx::SqlitePool) {
    let home = tempfile::tempdir().unwrap();
    let pool = crate::open(&home.path().join("state.db")).await.unwrap();
    Tasks::new(pool.clone())
        .create(NewTask {
            id: "t",
            session_id: Some("owner"),
            title: "task",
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
    (home, pool)
}

fn command() -> TaskRunAdmission<'static> {
    TaskRunAdmission {
        task_id: "t",
        run_id: "r",
        turn_id: "turn",
        session_id: "owner",

        expected_status: TaskStatus::Pending,
        lease_owner: None,
        notify_requested: true,
        notify_target: Some("destination"),
    }
}

#[tokio::test]
async fn each_admission_write_rolls_back_then_one_retry_can_commit() {
    for statement in [
        "UPDATE ON agent_tasks",
        "INSERT ON task_runs",
        "INSERT ON turn_checkpoints",
        "INSERT ON task_events",
    ] {
        let (_home, pool) = fixture().await;
        sqlx::query(&format!(
            "CREATE TRIGGER fail_start BEFORE {statement} BEGIN SELECT RAISE(ABORT,'injected'); END"
        ))
        .execute(&pool)
        .await
        .unwrap();
        assert!(
            command()
                .commit(&pool, "original", r#"{"version":"1"}"#)
                .await
                .unwrap_err()
                .to_string()
                .contains("injected")
        );
        let before: (String,Option<String>,bool,Option<String>) = sqlx::query_as(
            "SELECT status,current_turn_id,completion_notify_requested,completion_notify_target FROM agent_tasks WHERE id='t'"
        ).fetch_one(&pool).await.unwrap();
        assert_eq!(before, ("pending".into(), None, false, None));
        assert_eq!(Runs::new(pool.clone()).count_by_task("t").await.unwrap(), 0);
        assert!(
            Checkpoints::new(pool.clone())
                .get("turn")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            crate::Events::new(pool.clone())
                .list("t", 5)
                .await
                .unwrap()
                .is_empty()
        );
        sqlx::query("DROP TRIGGER fail_start")
            .execute(&pool)
            .await
            .unwrap();
        command()
            .commit(&pool, "original", r#"{"version":"1"}"#)
            .await
            .unwrap();
        assert!(
            command()
                .commit(&pool, "original", r#"{"version":"1"}"#)
                .await
                .is_err()
        );
        let events = crate::Events::new(pool.clone()).list("t", 5).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].run_id.as_deref(), Some("r"));
        let cp = Checkpoints::new(pool.clone())
            .get("turn")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cp.user_message, "original");
        assert_eq!(cp.run_id.as_deref(), Some("r"));
    }
}

#[tokio::test]
async fn the_live_worker_must_own_the_claimed_turn_and_lease() {
    let (_home, pool) = fixture().await;
    let queue = TaskDispatch::new(pool.clone());
    queue.enqueue("t", "original").await.unwrap();
    let row = queue.claim_leased("worker", 60, 1).await.unwrap().unwrap();
    let mut start = TaskRunAdmission {
        turn_id: &row.turn_id,
        session_id: &row.session_id,
        lease_owner: Some("stale"),
        ..command()
    };
    assert!(
        start
            .commit(&pool, "original", r#"{"version":"1"}"#)
            .await
            .is_err()
    );
    start.lease_owner = Some("worker");
    start
        .commit(&pool, "original", r#"{"version":"1"}"#)
        .await
        .unwrap();
    assert_eq!(Runs::new(pool.clone()).count_by_task("t").await.unwrap(), 1);
}

#[tokio::test]
async fn recovery_cannot_reopen_half_a_run_or_write_an_initial_boundary_after_pause() {
    let (_home, pool) = fixture().await;
    command()
        .commit(&pool, "original", r#"{"version":"1"}"#)
        .await
        .unwrap();
    let runs = Runs::new(pool.clone());
    runs.close("r", crate::RunStatus::Waiting, None)
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER fail_activation BEFORE UPDATE OF current_turn_id ON agent_tasks BEGIN SELECT RAISE(ABORT,'activation refused'); END").execute(&pool).await.unwrap();
    assert!(
        crate::admission::resume(&pool, "t", "r", "turn", "owner")
            .await
            .is_err()
    );
    assert_eq!(runs.get("r").await.unwrap().unwrap().status, "waiting");
    let checkpoints = Checkpoints::new(pool.clone());
    checkpoints.finish("turn", "suspended").await.unwrap();
    assert!(
        checkpoints
            .save_round(
                "turn",
                "owner",
                "original",
                "[]",
                0,
                "{}",
                Some("r"),
                Some("round")
            )
            .await
            .is_err()
    );
    let cp = checkpoints.get("turn").await.unwrap().unwrap();
    assert_eq!(cp.status, "suspended");
    assert!(cp.start_input_json.is_some());
}

#[tokio::test]
async fn an_expired_worker_cannot_reacquire_or_settle_a_new_claim() {
    use crate::dispatch::DispatchOutcome;
    let (_home, pool) = fixture().await;
    let queue = TaskDispatch::new(pool.clone());
    queue.enqueue("t", "original").await.unwrap();
    let old = queue
        .claim_leased("departed", -1, 1)
        .await
        .unwrap()
        .unwrap();
    assert!(!queue.heartbeat(&old, "departed", 60).await.unwrap());
    assert!(
        !queue
            .settle_claim(&old, "departed", DispatchOutcome::Completed)
            .await
            .unwrap()
    );
    assert_eq!(queue.expire_stale().await.unwrap().len(), 1);
    assert_eq!(
        Tasks::new(pool.clone())
            .get("t")
            .await
            .unwrap()
            .unwrap()
            .status,
        TaskStatus::NeedsAttention
    );
    assert!(queue.resume_unstarted("t").await.unwrap());
    let current = queue.claim_leased("next", 60, 1).await.unwrap().unwrap();
    for outcome in [
        DispatchOutcome::Completed,
        DispatchOutcome::Busy,
        DispatchOutcome::Failed("stale"),
    ] {
        assert!(!queue.settle_claim(&old, "departed", outcome).await.unwrap());
    }
    let mut wrong_turn = current.clone();
    wrong_turn.turn_id.push_str("-old");
    assert!(
        !queue
            .settle_claim(&wrong_turn, "next", DispatchOutcome::Failed("stale"))
            .await
            .unwrap()
    );
    assert!(queue.heartbeat(&current, "next", 60).await.unwrap());
    assert_eq!(
        Tasks::new(pool.clone())
            .get("t")
            .await
            .unwrap()
            .unwrap()
            .status,
        TaskStatus::Pending
    );
    sqlx::query("CREATE TRIGGER refuse_ack BEFORE UPDATE ON task_dispatch BEGIN SELECT RAISE(ABORT,'ack'); END").execute(&pool).await.unwrap();
    assert!(
        queue
            .settle_claim(&current, "next", DispatchOutcome::Failed("failure"))
            .await
            .is_err()
    );
    assert!(queue.heartbeat(&current, "next", 60).await.unwrap());
    assert_eq!(
        Tasks::new(pool).get("t").await.unwrap().unwrap().status,
        TaskStatus::Pending
    );
}

#[tokio::test]
async fn an_interruption_either_side_of_completion_preserves_follow_up() {
    use crate::dispatch::DispatchOutcome;
    for restart_before_completion in [false, true] {
        let (_home, pool) = fixture().await;
        let queue = TaskDispatch::new(pool.clone());
        queue.enqueue("t", "original").await.unwrap();
        let row = queue.claim_leased("first", 60, 1).await.unwrap().unwrap();
        TaskRunAdmission {
            turn_id: &row.turn_id,
            session_id: &row.session_id,
            lease_owner: Some("first"),
            ..command()
        }
        .commit(&pool, "original", r#"{"version":"1"}"#)
        .await
        .unwrap();
        if restart_before_completion {
            queue.reconcile().await.unwrap();
        }
        Tasks::new(pool.clone())
            .finish_run("t", TaskStatus::Done, None, Some("r"))
            .await
            .unwrap();
        if !restart_before_completion {
            queue.reconcile().await.unwrap();
        }
        queue
            .continue_finished("t", "follow-up", "[]", "message-2", "[]")
            .await
            .unwrap();
        let next = queue.claim_leased("second", 60, 1).await.unwrap().unwrap();
        assert_ne!(next.turn_id, row.turn_id);
        assert!(
            !queue
                .settle_claim(&row, "first", DispatchOutcome::Failed("old error"))
                .await
                .unwrap()
        );
        assert!(queue.heartbeat(&next, "second", 60).await.unwrap());
        assert_eq!(Runs::new(pool).count_by_task("t").await.unwrap(), 1);
    }
}

#[tokio::test]
async fn completed_workbench_document_queues_only_the_new_followup() {
    let (_home, pool) = fixture().await;
    let queue = TaskDispatch::new(pool.clone());
    let tasks = Tasks::new(pool.clone());
    sqlx::query("INSERT INTO conversation_handoffs(task_id,session_id,message_id,instruction,context,evidence_json)
                 VALUES('t','owner','initial','summarize the upload','','[]')")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO workbench_documents(task_id,version,revision,checkpoint,closed) VALUES('t',1,7,'{}',1)")
        .execute(&pool).await.unwrap();
    tasks.finish("t", TaskStatus::Done).await.unwrap();
    assert!(queue.get("t").await.unwrap().is_none());
    queue
        .continue_finished("t", "translate the delivered file", "[]", "followup", "[]")
        .await
        .unwrap();
    let dispatch = queue.get("t").await.unwrap().unwrap();
    assert_eq!(dispatch.message, "translate the delivered file");
    assert_eq!(dispatch.state, "pending");
    assert!(
        queue
            .continue_finished("t", "translate the delivered file", "[]", "followup", "[]")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_reviewed_run_has_one_owner_even_without_its_strategy_checkpoint() {
    let (_home, pool) = fixture().await;
    let mut tx = pool.begin().await.unwrap();
    command()
        .admit_on(
            &mut tx,
            jeeves_kernel::lifecycle::TaskExecutor::ReviewedDocument,
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let plan = Checkpoints::new(pool.clone())
        .recovery_plan()
        .await
        .unwrap();
    assert!(plan.turns.is_empty());
    assert_eq!(plan.documents, ["t"]);
    assert!(
        Tasks::new(pool.clone())
            .active("owner")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        sqlx::query("UPDATE task_runs SET executor='react' WHERE id='r'")
            .execute(&pool)
            .await
            .is_err()
    );
    assert!(sqlx::query("INSERT INTO turn_checkpoints(turn_id,session_id,run_id,user_message,messages_json) VALUES('turn','owner','r','original','[]')").execute(&pool).await.is_err());
}

#[tokio::test]
async fn an_unsettled_operation_survives_an_empty_transcript() {
    let (_home, pool) = fixture().await;
    command().commit(&pool, "deliver", "{}").await.unwrap();
    sqlx::query("INSERT INTO tool_operations(id,task_id,run_id,turn_id,session_id,round_id,execution_key,tool,input_json,input_digest) VALUES('op','t','r','turn','owner','1','call','courier/submit','{}','digest')")
        .execute(&pool).await.unwrap();
    assert!(
        crate::admission::resume(&pool, "t", "r", "turn", "owner")
            .await
            .is_err()
    );
    assert!(
        Tasks::new(pool.clone())
            .finish_run_with_summary("t", TaskStatus::Done, None, Some("r"), Some("sent"))
            .await
            .is_err()
    );
    let receipts: i64 =
        sqlx::query_scalar("SELECT count(*) FROM task_completions WHERE task_id='t'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(receipts, 0);
}
