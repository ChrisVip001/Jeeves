use jeeves_physical::handoff::{Evidence, Handoff, Observation, Progress};

fn handoff() -> Handoff {
    Handoff {
        source: "Simulation".into(),
        device: "bay".into(),
        requester: "owner".into(),
        goal: "job".into(),
        revision: 2,
        operation: "op".into(),
        parcel: "box".into(),
        destination: "desk".into(),
    }
}

#[test]
fn delivery_requires_matching_scope_and_a_timely_receipt() {
    let task = handoff();
    let receipt = || Evidence {
        handoff: task.clone(),
        at: 5,
    };
    let assess =
        |observed, last_seen| task.assess(Observation::Succeeded { last_seen }, observed, 10);
    assert_eq!(
        assess(Some(receipt()), Some(6)).unwrap(),
        Progress::Delivered(receipt())
    );
    assert!(assess(None, Some(6)).is_err());
    assert!(assess(Some(receipt()), None).is_err());
    assert!(assess(Some(receipt()), Some(4)).is_err());
    assert!(assess(Some(receipt()), Some(10)).is_err());
    let mut late = receipt();
    late.at = 10;
    assert!(assess(Some(late), Some(10)).is_err());
    for change in [
        |h: &mut Handoff| h.source = "Physical".into(),
        |h: &mut Handoff| h.device = "another bay".into(),
        |h: &mut Handoff| h.requester = "someone".into(),
        |h: &mut Handoff| h.goal = "other".into(),
        |h: &mut Handoff| h.revision = 1,
        |h: &mut Handoff| h.operation = "other".into(),
        |h: &mut Handoff| h.parcel = "other".into(),
        |h: &mut Handoff| h.destination = "other".into(),
    ] {
        let mut other = receipt();
        change(&mut other.handoff);
        assert!(assess(Some(other), Some(6)).is_err());
    }
}

#[test]
fn conflicting_or_partial_records_cannot_prove_delivery_or_a_stop() {
    let task = handoff();
    let receipt = Evidence {
        handoff: task.clone(),
        at: 5,
    };
    assert!(
        task.assess(Observation::Running, Some(receipt), 10)
            .is_err()
    );
    for (stopped_at, staged) in [(None, Some(true)), (Some(3), None)] {
        assert!(
            task.assess(Observation::Cancelled { stopped_at, staged }, None, 10)
                .is_err()
        );
    }
}
