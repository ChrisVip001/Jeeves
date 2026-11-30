use super::*;
use tokio::sync::oneshot;

async fn desk(restored: Vec<PendingRow>) -> (ApprovalDesk, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    let pool = jeeves_state::open(&home.path().join("state.db"))
        .await
        .unwrap();
    (
        ApprovalDesk::new(jeeves_state::Grants::new(pool), restored),
        home,
    )
}

fn question(
    turn: &str,
    request: &str,
    tool: &str,
    version: i32,
    timeout: Duration,
) -> (Waiting, oneshot::Receiver<(bool, String)>) {
    let (tx, rx) = oneshot::channel();
    let ask = ApprovalRequestedNotification {
        turn_id: turn.into(),
        request_id: request.into(),
        tool: tool.into(),
        args_preview: String::new(),
        reason: String::new(),
        expires_in_ms: 120_000,
        version,
    };
    (Waiting::new(tx, None, ask, timeout), rx)
}

fn restored_row(turn: &str, request: &str, version: i64) -> PendingRow {
    PendingRow {
        turn_id: turn.into(),
        request_id: request.into(),
        tool: "run_command".into(),
        args_preview: "ls".into(),
        session_id: "s".into(),
        reason: String::new(),
        version,
        expires_at: i64::MAX,
    }
}

#[tokio::test]
async fn a_live_question_is_taken_once_and_an_expired_one_is_too_late() {
    let (desk, _home) = desk(Vec::new()).await;
    let (live, _rx) = question("t1", "a1", "test", 1, Duration::from_secs(60));
    desk.insert("t1", "a1", live);
    assert!(desk.take_live("t1", "a1").is_some());
    assert!(desk.take_live("t1", "a1").is_none());
    let (stale, _rx2) = question("t1", "a2", "test", 1, Duration::ZERO);
    desk.insert("t1", "a2", stale);
    assert!(desk.take_live("t1", "a2").is_none());
    assert!(desk.snapshots().is_empty());
}

#[tokio::test]
async fn dropping_a_turn_returns_its_questions_and_leaves_others() {
    let (desk, _home) = desk(Vec::new()).await;
    let (a, _ra) = question("t1", "a1", "test", 1, Duration::from_secs(60));
    let (b, _rb) = question("t2", "b1", "test", 1, Duration::from_secs(60));
    desk.insert("t1", "a1", a);
    desk.insert("t2", "b1", b);
    assert_eq!(desk.drop_turn("t1"), vec!["a1".to_string()]);
    assert!(desk.drop_turn("t1").is_empty());
    let turns = [("t1".to_string(), "x"), ("t2".to_string(), "y")];
    let found = desk.requests_for(&turns);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].0, found[0].1.request_id.as_str()), ("y", "b1"));
}

#[tokio::test]
async fn a_revised_instruction_refuses_waiting_sends_only() {
    let (desk, _home) = desk(Vec::new()).await;
    let (send, mut send_rx) = question("t1", "s", "email_send", 1, Duration::from_secs(60));
    let (other, _other_rx) = question("t1", "o", "test", 1, Duration::from_secs(60));
    desk.insert("t1", "s", send);
    desk.insert("t1", "o", other);
    desk.withdraw_sends("t1");
    assert_eq!(send_rx.try_recv().unwrap(), (false, "task revision".into()));
    assert!(desk.take_live("t1", "o").is_some());
}

#[tokio::test]
async fn an_answer_to_an_old_version_is_refused_for_live_and_restored_questions() {
    let (desk, _home) = desk(vec![restored_row("t9", "r1", 3)]).await;
    let (live, _rx) = question("t1", "a1", "test", 2, Duration::from_secs(60));
    desk.insert("t1", "a1", live);
    assert!(desk.check_version("t1", "a1", 2).is_ok());
    assert!(
        desk.check_version("t1", "a1", 1)
            .unwrap_err()
            .contains("version 2")
    );
    assert!(
        desk.check_version("t9", "r1", 1)
            .unwrap_err()
            .contains("version 3")
    );
    assert!(desk.check_version("nobody", "x", 1).is_ok());
}

#[tokio::test]
async fn a_restored_question_missing_from_the_store_is_too_late_and_grants_no_yes() {
    let (desk, _home) = desk(vec![restored_row("t9", "r1", 1)]).await;
    assert!(
        desk.answer_restored("t1", "zz", true, "owner")
            .await
            .is_none()
    );
    let answered = desk.answer_restored("t9", "r1", true, "owner").await;
    assert_eq!(answered, Some(Ok(false)));
    assert!(desk.restored_rows().is_empty());
    assert!(desk.resume_table().lock().unwrap().is_empty());
}

#[tokio::test]
async fn boot_recovery_forgets_settled_turns_only() {
    let (desk, _home) = desk(vec![restored_row("t1", "a", 1), restored_row("t2", "b", 1)]).await;
    desk.forget_restored(&["t1".to_string()]);
    let rows = desk.restored_rows();
    assert_eq!((rows.len(), rows[0].turn_id.as_str()), (1, "t2"));
}
