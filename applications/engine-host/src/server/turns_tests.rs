use super::*;

fn registry() -> TurnRegistry {
    TurnRegistry::new(tokio::sync::watch::channel(()).0)
}

#[test]
fn one_turn_per_session_and_the_cap_counts_every_session() {
    let turns = registry();
    turns.reserve("t1", "s1", 2).unwrap();
    assert!(matches!(
        turns.reserve("t2", "s1", 2),
        Err(AdmissionError::SessionBusy(holder)) if holder == "t1"
    ));
    turns.reserve("t2", "s2", 2).unwrap();
    assert!(matches!(
        turns.reserve("t3", "s3", 2),
        Err(AdmissionError::AtCapacity {
            running: 2,
            limit: 2
        })
    ));
    turns.release("t1");
    turns.reserve("t3", "s3", 2).unwrap();
}

#[tokio::test]
async fn releasing_a_slot_wakes_a_waiter() {
    let turns = registry();
    turns.reserve("t1", "s1", 1).unwrap();
    let mut changes = turns.subscribe();
    turns.release("t1");
    changes.changed().await.unwrap();
}

#[test]
fn a_pause_mark_lands_only_on_a_live_turn_and_is_consumed_once() {
    let turns = registry();
    assert!(!turns.suspend("ghost"));
    assert!(!turns.take_suspending("ghost"));
    let (interrupt, _) = turns.reserve("t1", "s1", 0).unwrap();
    assert!(turns.suspend("t1"));
    assert!(interrupt.is_cancelled());
    assert!(turns.take_suspending("t1"));
    assert!(!turns.take_suspending("t1"));
}

#[test]
fn release_clears_a_pause_mark_left_by_the_finished_turn() {
    let turns = registry();
    turns.reserve("t1", "s1", 0).unwrap();
    turns.suspend("t1");
    turns.release("t1");
    assert!(!turns.take_suspending("t1"));
}

#[test]
fn steering_counts_additions_and_skips_channel_turns() {
    let turns = registry();
    assert!(turns.steer("s1", "more").is_none());
    turns.reserve("t1", "s1", 0).unwrap();
    assert_eq!(turns.steer("s1", "a"), Some(("t1".into(), 1)));
    assert_eq!(turns.steer("s1", "b"), Some(("t1".into(), 2)));
    let channel = format!("{}x", jeeves_protocol::CHANNEL_TURN_PREFIX);
    turns.reserve(&channel, "s2", 0).unwrap();
    assert!(turns.steer("s2", "c").is_none());
}

#[test]
fn active_rows_filter_by_session_and_interrupt_reports_presence() {
    let turns = registry();
    turns.reserve("t1", "s1", 0).unwrap();
    turns.reserve("t2", "s2", 0).unwrap();
    assert_eq!(turns.active(None).len(), 2);
    let only = turns.active(Some("s2"));
    assert_eq!((only.len(), only[0].0.as_str()), (1, "t2"));
    assert!(turns.interrupt("t1"));
    assert!(!turns.interrupt("ghost"));
}
