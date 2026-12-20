use super::*;
use Command::*;

struct Fixture {
    root: tempfile::TempDir,
    plan: Plan,
}
impl Fixture {
    fn new() -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        Self {
            root: tempfile::tempdir().unwrap(),
            plan: Plan {
                owner: "owner".into(),
                goal_id: "follow-1".into(),
                goal_revision: 2,
                operation: "handoff-1".into(),
                input_ref: "approved-version".into(),
                parcel: "sample".into(),
                destination: "booth".into(),
                expires_unix: now + 600,
            },
        }
    }
    fn command(&self, command: Command) -> io::Result<Report> {
        simulate(self.root.path(), &self.plan, command)
    }
    fn expect(&self, command: Command, status: Status) -> Report {
        let report = self.command(command).unwrap();
        assert_eq!(report.status, status, "{command:?}");
        assert_eq!(report.operation, self.plan.operation);
        assert_eq!(report.receipt.is_some(), status == Status::Delivered);
        report
    }
    fn dir(&self) -> std::path::PathBuf {
        self.root.path().join(&self.plan.operation)
    }
    fn journal(&self) -> Journal {
        Journal::open(self.dir().join("grant.json")).unwrap()
    }
    fn device(&self) -> Simulator {
        Simulator::open(
            self.dir().join("world.json"),
            Binding::new(&self.plan).unwrap().grant,
        )
        .unwrap()
    }
    fn begin(&self) {
        self.expect(Observe, Status::Ready);
        self.expect(Submit, Status::Running);
    }
}

#[test]
fn lost_reply_requires_explicit_query_even_after_reconnect() {
    let f = Fixture::new();
    for command in [View, Submit, Arrive, Query] {
        assert!(f.command(command).is_err());
    }
    assert!(!f.dir().exists());
    f.begin();
    let binding = Binding::new(&f.plan).unwrap();
    let journal = f.journal();
    let phase = || journal.inspect(&binding.scope, &binding.intent).unwrap();
    assert_eq!(phase(), Phase::Unknown);
    let unknown = f.expect(LoseReceipt, Status::Unknown);
    assert_eq!(unknown.queries, 0);
    assert_eq!(unknown.staged, None);
    assert_eq!(f.device().counts().unwrap().handoffs, 1);
    for command in [Arrive, LoseReceipt, Observe, Submit, Stage] {
        assert!(f.command(command).is_err());
        assert_eq!(f.command(View).unwrap(), unknown);
    }
    assert_eq!(phase(), Phase::Unknown);
    f.expect(Reconnect, Status::Unknown);
    assert_eq!(f.device().counts().unwrap().queries, 0);
    let first = f.expect(Query, Status::Delivered);
    assert_eq!(first.queries, 1);
    assert_eq!(first.submissions, 1);
    assert!(matches!(phase(), Phase::Confirmed(_)));
    assert_eq!(first, f.command(View).unwrap());
    assert_eq!(first.receipt, f.expect(Query, Status::Delivered).receipt);
    assert!(f.command(Submit).is_err());
    assert_eq!(f.device().counts().unwrap().handoffs, 1);
}

#[test]
fn an_unknown_result_after_a_crash_is_never_submitted_again() {
    for sent in [false, true] {
        let f = Fixture::new();
        f.expect(Observe, Status::Ready);
        let journal = f.journal();
        let binding = Binding::new(&f.plan).unwrap();
        let lease = journal.takeover(&binding.scope).unwrap();
        let latest = Store::<Snapshot>::open(f.dir().join("observation.json")).unwrap();
        let reading = latest
            .update(|s| {
                s.report = None;
                Ok(s.reading.clone().unwrap())
            })
            .unwrap();
        let device = f.device();
        lease.prepare(&binding.intent).unwrap();
        lease
            .resolve(
                &binding.intent,
                || {
                    if sent {
                        device.submit(&reading)?;
                        device.finish(&reading.operation, false)?;
                    }
                    Ok(None)
                },
                || panic!(),
            )
            .unwrap();
        f.expect(View, Status::Unknown);
        assert!(f.command(Submit).is_err());
        f.expect(Reconnect, Status::Unknown);
        let status = if sent {
            Status::Delivered
        } else {
            Status::Unknown
        };
        let result = f.expect(Query, status);
        assert_eq!(result.submissions, u64::from(sent));
        for command in [Observe, Submit, Arrive] {
            assert!(f.command(command).is_err());
        }
        if !sent {
            f.expect(Withdraw, Status::Withdrawn);
        }
        assert_eq!(device.counts().unwrap().handoffs, u64::from(sent));
    }
}

#[test]
fn only_one_of_two_conflicting_clients_can_submit() {
    let f = Fixture::new();
    f.expect(Observe, Status::Ready);
    std::thread::scope(|scope| {
        let first = scope.spawn(|| f.command(Submit));
        let second = f.command(Submit);
        assert_ne!(first.join().unwrap().is_ok(), second.is_ok());
    });
    f.expect(Disconnect, Status::Unknown);
    f.expect(Query, Status::Unknown);
    f.expect(Reconnect, Status::Unknown);
    assert!(f.command(Submit).is_err());
    f.expect(Query, Status::Running);
    f.expect(Arrive, Status::Delivered);
    assert!(f.command(Arrive).is_err());
    assert_eq!(f.device().counts().unwrap().submissions, 1);
    assert_eq!(f.device().counts().unwrap().handoffs, 1);
}

#[test]
fn cancel_acknowledgement_and_confirmed_stop_are_distinct() {
    for cancel in [Cancel, Withdraw] {
        let f = Fixture::new();
        f.begin();
        assert!(f.command(Stop).is_err());
        assert!(f.expect(Stage, Status::Running).staged.unwrap());
        assert_eq!(
            f.expect(cancel, Status::CancelRequested).withdrawn,
            cancel == Withdraw
        );
        f.expect(Acknowledge, Status::Acknowledged);
        f.expect(Query, Status::Acknowledged);
        if cancel == Withdraw {
            assert!(f.command(Arrive).is_err());
            assert!(f.command(Submit).is_err());
        }
        let stopped = f.expect(Stop, Status::Stopped);
        assert_eq!(stopped.staged, Some(true));
        assert!(f.command(Arrive).is_err());
        assert_eq!(f.device().counts().unwrap().handoffs, 0);
    }
    let f = Fixture::new();
    f.begin();
    f.expect(Cancel, Status::CancelRequested);
    f.expect(Acknowledge, Status::Acknowledged);
    f.expect(Arrive, Status::Delivered);
    assert!(f.command(Stop).is_err());
}

#[test]
fn moving_a_parcel_invalidates_the_observation_and_can_prevent_delivery() {
    let f = Fixture::new();
    let before = f.expect(Observe, Status::Ready);
    f.expect(MoveParcel, Status::ObserveAgain);
    assert!(f.command(Submit).is_err());
    f.expect(Observe, Status::ObserveAgain);
    f.expect(ResetScene, Status::ObserveAgain);
    assert!(f.command(Submit).is_err());
    let fresh = f.expect(Observe, Status::Ready);
    assert_ne!(before.observation, fresh.observation);
    f.expect(Submit, Status::Running);
    f.expect(MoveParcel, Status::Running);
    assert!(f.expect(Arrive, Status::Failed).failure.is_some());
    assert_eq!(f.device().counts().unwrap().handoffs, 0);
}

#[test]
fn authorization_binds_approved_owner_input_and_entire_assignment() {
    let f = Fixture::new();
    let ready = f.expect(Observe, Status::Ready);
    let p = &f.plan;
    for changed in [
        Plan {
            owner: "other".into(),
            ..p.clone()
        },
        Plan {
            goal_id: "other".into(),
            ..p.clone()
        },
        Plan {
            goal_revision: 3,
            ..p.clone()
        },
        Plan {
            parcel: "other".into(),
            ..p.clone()
        },
        Plan {
            destination: "other".into(),
            ..p.clone()
        },
        Plan {
            operation: "../private".into(),
            ..p.clone()
        },
        Plan {
            input_ref: "changed".into(),
            ..p.clone()
        },
        Plan {
            expires_unix: p.expires_unix + 1,
            ..p.clone()
        },
    ] {
        for command in [View, Query, Submit, Withdraw] {
            assert!(simulate(f.root.path(), &changed, command).is_err());
        }
    }
    // An independently bound operation can be withdrawn before it starts.
    // It cannot read, submit, or cancel the first one.
    let other = Plan {
        operation: "other".into(),
        ..p.clone()
    };
    for command in [View, Query, Submit, Cancel] {
        assert!(simulate(f.root.path(), &other, command).is_err());
    }
    let revoked = simulate(f.root.path(), &other, Withdraw).unwrap();
    assert_eq!(revoked.operation, other.operation);
    assert_eq!(revoked.status, Status::Withdrawn);
    assert_eq!(f.command(View).unwrap(), ready);
    assert!(f.expect(Withdraw, Status::Withdrawn).withdrawn);
    for command in [Observe, Submit, ResetScene, Arrive] {
        assert!(f.command(command).is_err());
    }
    assert_eq!(f.device().counts().unwrap().submissions, 0);
}

#[test]
fn expired_approval_can_only_reconcile_or_stop_the_original_operation() {
    let f = Fixture::new();
    let expired = Plan {
        expires_unix: 1,
        ..f.plan.clone()
    };
    assert!(simulate(f.root.path(), &expired, Observe).is_err());
    let call = |command| operate(f.root.path(), &f.plan, command, f.plan.expires_unix);
    f.expect(Observe, Status::Ready);
    assert!(call(Submit).is_err());
    f.expect(Submit, Status::Running);
    for command in [
        Observe,
        Stage,
        Submit,
        MoveParcel,
        Arrive,
        LoseReceipt,
        Disconnect,
    ] {
        assert!(call(command).is_err());
    }
    for (command, status) in [
        (Query, Status::Running),
        (Withdraw, Status::CancelRequested),
        (Acknowledge, Status::Acknowledged),
        (Stop, Status::Stopped),
    ] {
        assert_eq!(call(command).unwrap().status, status);
    }
    let g = Fixture::new();
    g.begin();
    g.expect(LoseReceipt, Status::Unknown);
    let result = operate(g.root.path(), &g.plan, Query, g.plan.expires_unix).unwrap();
    assert_eq!(result.status, Status::Delivered);
    assert_eq!(result.submissions, 1);
}

#[test]
fn view_reads_only_matching_evidence_and_never_queries_the_device() {
    let f = Fixture::new();
    f.begin();
    f.expect(Arrive, Status::Delivered);
    let device = f.device();
    let before = device.events().unwrap();
    let record = Store::<Snapshot>::open(f.dir().join("observation.json")).unwrap();
    record
        .update(|s| {
            s.report
                .as_mut()
                .unwrap()
                .receipt
                .as_mut()
                .unwrap()
                .destination = "other".into();
            Ok(())
        })
        .unwrap();
    assert!(f.command(View).is_err());
    assert_eq!(before, device.events().unwrap());
}

#[test]
fn withdrawal_before_initial_observation_survives_a_restart() {
    for opened in [false, true] {
        let f = Fixture::new();
        if opened {
            let binding = Binding::new(&f.plan).unwrap();
            f.journal()
                .delegate(&binding.scope, &[binding.intent], &[binding.message])
                .unwrap();
        }
        let expired = operate(f.root.path(), &f.plan, Withdraw, f.plan.expires_unix).unwrap();
        assert_eq!(expired.status, Status::Withdrawn);
        assert_eq!(expired.submissions, 0);
        assert_eq!(f.command(View).unwrap(), expired);
        assert!(f.command(Observe).is_err());
        assert!(f.command(Submit).is_err());
        let other = Plan {
            destination: "another bay".into(),
            ..f.plan.clone()
        };
        assert!(simulate(f.root.path(), &other, View).is_err());
    }
}

#[test]
fn interrupted_withdrawal_cannot_hide_an_earlier_lost_arrival_receipt() {
    let f = Fixture::new();
    f.begin();
    f.expect(LoseReceipt, Status::Unknown);
    let binding = Binding::new(&f.plan).unwrap();
    f.journal()
        .withdraw(&binding.scope, &binding.message.id)
        .unwrap();
    let result = f.expect(Query, Status::Delivered);
    assert!(result.withdrawn);
    assert_eq!(result.submissions, 1);
    assert_eq!(f.command(View).unwrap(), result);
}

#[test]
fn delegated_action_cannot_be_reenabled_after_withdrawal() {
    let f = Fixture::new();
    f.expect(Observe, Status::Ready);
    let binding = Binding::new(&f.plan).unwrap();
    let journal = f.journal();
    journal
        .withdraw(&binding.scope, &binding.message.id)
        .unwrap();
    assert!(f.command(Submit).is_err());
    assert_eq!(f.device().counts().unwrap().submissions, 0);
}
