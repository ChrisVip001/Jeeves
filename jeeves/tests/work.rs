use jeeves::Goal;
use jeeves::commitments::{
    Account, Policy, Skill, Status,
    work::{Change, Feedback, Finding, Options, Outcome, Source},
};
use jeeves_physical::protocol::Plan;
use serde_json::{Value, json};
use std::{io, path::Path};

const WEEK: i64 = 7 * 1440;

fn account(dir: &Path) -> io::Result<Account> {
    Account::open(dir.join("account.db"), "owner")
}

fn follow(owner: &Account, id: &str, workspace: Option<&str>, options: Value) -> io::Result<()> {
    owner.follow(
        Goal::new(id, 1, "owner", "Review")?,
        workspace.map(|_| id.into()),
        workspace.map(|w| Source {
            workspace: w.into(),
            path: "report.md".into(),
            baseline: "v1".into(),
        }),
        serde_json::from_value::<Options>(options)?,
        480,
        1,
    )
}

fn publish(owner: &Account, version: u64, scopes: &[&str], now: i64) -> io::Result<()> {
    owner.publish(
        "review",
        Skill {
            version,
            message: format!("Check {version}"),
            requires: scopes.iter().map(|s| s.to_string()).collect(),
        },
        now,
    )
}

#[test]
fn json_accounts_migrate_once_with_their_schedules_and_notices() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("source");
    let owner = account(&source)?;
    for id in ["due", "done"] {
        follow(&owner, id, Some("project"), json!({}))?;
    }
    assert!(owner.check_work("done", 1, 480, 480, |_, _| Ok("v2".into()))?);
    let mut saved = serde_json::to_value(owner.view()?)?;
    saved["inbox"] = serde_json::to_value(owner.outbox()?)?;
    let older = json!({
        "goal": "Review a saved item", "source": "owner", "created_at": 0,
        "revision": 1, "trigger": {"Event": {"confirmation": null}},
        "status": "Waiting", "due_at": 600, "next_check": 600,
        "revoked_at": null, "evidence": null, "rescheduled": [],
    });
    saved["commitments"]["older-record"] = older.clone();
    let home = dir.path().join("home");
    std::fs::create_dir(&home)?;
    let json = home.join("account.json");
    std::fs::write(&json, serde_json::to_vec(&saved)?)?;

    let owner = account(&home)?;
    assert!(!json.exists());
    let mut migrated = serde_json::to_value(owner.view()?)?;
    migrated["inbox"] = serde_json::to_value(owner.outbox()?)?;
    assert_eq!(migrated, saved);
    let kept: Value = serde_json::from_slice(&std::fs::read(home.join("account.json.migrated"))?)?;
    assert_eq!(kept, saved);
    assert!(owner.check_work("due", 1, 480, 480, |_, _| Ok("v2".into()))?);
    let notices = owner.outbox()?;
    assert_eq!(notices.len(), 2);
    assert_ne!(notices[0].id, notices[1].id);

    // A stale copy must never replace the migrated account.
    std::fs::write(&json, serde_json::to_vec(&saved)?)?;
    assert_eq!(account(&home)?.outbox()?.len(), 2);
    Ok(())
}

#[test]
fn a_damaged_json_account_is_left_untouched() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let json = dir.path().join("account.json");
    std::fs::write(&json, b"{\"owner\":")?;
    for _ in 0..2 {
        assert!(account(dir.path()).is_err());
        assert_eq!(std::fs::read(&json)?, b"{\"owner\":");
    }
    std::fs::write(&json, b"{\"owner\":\"someone else\",\"now\":0}")?;
    assert!(account(dir.path()).is_err());
    Ok(())
}

#[test]
fn a_lost_database_is_never_replaced_with_an_empty_account() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let owner = account(dir.path())?;
    let path = dir.path().join("account.db");
    let backup = dir.path().join("backup");
    follow(&owner, "a", None, json!({}))?;
    std::fs::rename(&path, &backup)?;
    assert!(owner.view().is_err());
    assert!(account(dir.path()).is_err());
    assert!(!path.exists());
    std::fs::write(&path, b"")?;
    assert!(account(dir.path()).is_err());
    std::fs::rename(&backup, &path)?;
    assert_eq!(account(dir.path())?.query("a")?.due_at, 480);
    Ok(())
}

#[test]
fn pinned_and_live_bind_to_reviewed_scope_before_any_observation() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let owner = account(dir.path())?;
    publish(&owner, 1, &["report"], 1)?;
    let named = |follow: &str| json!({"weekly":{"name":"review","version":1,"follow":follow}});
    follow(&owner, "pin", None, named("Pinned"))?;
    follow(&owner, "live", Some("project"), named("Live"))?;
    publish(&owner, 2, &["report"], 1)?;
    assert!(follow(&owner, "stale", None, named("Live")).is_err());
    assert!(
        follow(
            &owner,
            "implicit",
            None,
            json!({"weekly":{"follow":"Live"}})
        )
        .is_err()
    );
    assert!(
        follow(
            &owner,
            "monitor",
            Some("project"),
            json!({"weekly":{},"on_change":true})
        )
        .is_err()
    );
    assert!(
        follow(
            &owner,
            "execute",
            Some("project"),
            json!({"weekly":{},"response":{"verify":"true","expires_at":999999}})
        )
        .is_err()
    );
    assert!(owner.outbox()?.is_empty());
    assert!(owner.check_work("pin", 1, 480, 480, |_, _| panic!("no file"))?);
    assert!(owner.check_work("live", 1, 480, 480, |_, _| Ok("v2".into()))?);
    let notices = owner.outbox()?;
    assert_eq!(
        (notices[0].skill_version, notices[0].message.as_str()),
        (Some(1), "Check 1")
    );
    assert_eq!(
        (notices[1].skill_version, notices[1].message.as_str()),
        (Some(2), "Changed · Check 2")
    );

    publish(&owner, 3, &["report", "costs"], 481)?;
    assert_eq!(owner.query("pin")?.status, Status::Waiting);
    assert_eq!(owner.query("live")?.status, Status::NeedsApproval);
    assert_eq!(owner.query("live")?.next_check, None);
    let next = 480 + WEEK;
    assert!(!owner.check_work("live", 1, next, next, |_, _| panic!("outside scope"))?);
    publish(&owner, 4, &["report", "costs"], next)?;
    assert!(
        owner
            .change_work("live", 1, Change::Approve { version: 3 }, next)
            .is_err()
    );
    assert!(
        owner
            .change_work("pin", 1, Change::Approve { version: 4 }, next)
            .is_err()
    );
    owner.change_work("live", 1, Change::Approve { version: 4 }, next)?;
    assert!(!owner.check_work("live", 1, next, next, |_, _| panic!("stale client"))?);
    assert!(owner.check_work("live", 2, next, next, |_, s| {
        assert_eq!(s.baseline, "v2");
        Ok("v2".into())
    })?);
    let reopened = account(dir.path())?;
    let state = reopened.view()?;
    let checks = &state.work["live"].checks;
    assert_eq!(checks[0].skill_version, Some(2));
    assert_eq!(checks[1].skill_version, Some(4));
    assert_eq!(checks[1].finding, Finding::Same);
    assert_eq!(checks[1].notice, None);
    assert_eq!(owner.outbox()?.len(), 2);
    assert_eq!(state.commitments["live"].due_at, next + WEEK);
    Ok(())
}

#[test]
fn policy_changes_preserve_weekly_wall_time_and_merge_missed_weeks_once() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let owner = account(dir.path())?;
    let other = account(dir.path())?;
    follow(&owner, "weekly", Some("project"), json!({"weekly":{}}))?;
    follow(&owner, "once", None, json!({}))?;
    let vacation = 2 * WEEK + 420;
    owner.set_policy(
        0,
        Policy {
            utc_offset: 60,
            quiet: Some((22 * 60, 9 * 60)),
            vacation_until: Some(vacation),
        },
        2,
    )?;
    assert_eq!(owner.query("weekly")?.due_at, 420);
    assert_eq!(owner.query("weekly")?.revision, 2);
    assert_eq!(owner.query("once")?.due_at, 480);
    assert_eq!(owner.query("once")?.revision, 1);
    assert!(other.set_policy(0, Policy::default(), 2).is_err());
    assert!(
        other
            .set_policy(
                1,
                Policy {
                    quiet: Some((5, 5)),
                    ..Default::default()
                },
                2
            )
            .is_err()
    );
    let state = owner.view()?;
    assert_eq!(state.policy_revision, 1);
    assert_eq!(state.commitments["weekly"].next_check, Some(vacation + 60));
    assert_eq!(owner.view()?.metrics(vacation).overdue, 0);
    for at in [421, vacation, vacation + 59] {
        assert!(!owner.check_work("weekly", 2, 420, at, |_, _| panic!("quiet"))?);
    }
    let now = vacation + 60;
    assert_eq!(owner.view()?.metrics(now).overdue, 2);
    assert!(other.check_work("weekly", 2, 420, now, |_, _| Ok("v2".into()))?);
    assert!(!owner.check_work("weekly", 2, 420, now, |_, _| panic!("stale trigger"))?);
    assert_eq!(owner.query("weekly")?.due_at, 3 * WEEK + 420);
    assert_eq!(owner.outbox()?.len(), 1);
    let stats = owner.view()?.metrics(now);
    assert_eq!(
        (stats.checks, stats.late, stats.merged, stats.overdue),
        (1, 1, 2, 1)
    );
    Ok(())
}

#[test]
fn owner_conflicts_derive_from_current_scopes_and_correctable_preferences() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let owner = account(dir.path())?;
    let other = account(dir.path())?;
    for (id, scope) in [("a", "project"), ("b", "project"), ("c", "private")] {
        follow(&owner, id, Some(scope), json!({"weekly":{}}))?;
    }
    let conflicts = owner.view()?.conflicts();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].at, 480);
    assert_eq!(conflicts[0].ids, ["a", "b"]);
    let key = "follow/conflicts";
    owner.preference(key, 0, Some(("off", "settings")), 1)?;
    assert!(other.view()?.conflicts().is_empty());
    owner.share("opt", key, 1, "reader", 200, 1)?;
    assert_eq!(owner.read_shared("opt", "reader", 1)?, "off");
    other.preference(key, 1, Some(("on", "correction")), 1)?;
    assert_eq!(owner.view()?.conflicts().len(), 1);
    assert!(owner.read_shared("opt", "reader", 1).is_err());
    owner.preference(key, 2, None, 1)?;
    assert!(other.preference(key, 2, Some(("off", "stale")), 1).is_err());
    assert!(owner.view()?.preferences[key].source.is_none());
    assert_eq!(owner.suggestion(key)?, None);
    owner.change_work("a", 1, Change::Dismiss { due_at: 480 }, 1)?;
    assert!(other.view()?.conflicts().is_empty());
    assert!(other.change_work("a", 1, Change::Pause, 1).is_err());
    for (id, rev) in [("a", 2), ("b", 1)] {
        assert!(owner.check_work(id, rev, 480, 480, |_, _| Ok("v1".into()))?);
    }
    assert_eq!(other.view()?.conflicts()[0].at, 480 + WEEK);
    assert!(
        other
            .change_work("b", 1, Change::Dismiss { due_at: 480 }, 480)
            .is_err()
    );
    other.change_work("a", 2, Change::Reschedule { due_at: 600 }, 480)?;
    assert!(owner.view()?.conflicts().is_empty());
    Ok(())
}

#[test]
fn competing_edits_cannot_reactivate_a_cancelled_commitment() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let owner = account(dir.path())?;
    let other = account(dir.path())?;
    follow(&owner, "a", Some("project"), json!({"weekly":{}}))?;
    let (first, second) = std::thread::scope(|s| {
        let a = s.spawn(|| owner.change_work("a", 1, Change::Pause, 1));
        let b = s.spawn(|| other.change_work("a", 1, Change::Reschedule { due_at: 600 }, 1));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_ne!(first.is_ok(), second.is_ok());
    owner.change_work("a", 2, Change::Revoke, 1)?;
    assert!(other.change_work("a", 2, Change::Pause, 1).is_err());
    assert!(
        other
            .change_work("a", 3, Change::Reschedule { due_at: 700 }, 1)
            .is_err()
    );
    let due = owner.query("a")?.due_at;
    assert!(!other.check_work("a", 3, due, due, |_, _| panic!("withdrawn"))?);
    assert!(owner.outbox()?.is_empty());
    Ok(())
}

#[test]
fn feedback_can_be_corrected_without_altering_the_underlying_evidence() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let owner = account(dir.path())?;
    follow(&owner, "a", Some("project"), json!({"weekly":{}}))?;
    assert!(owner.check_work("a", 1, 480, 480, |_, _| Ok("v1".into()))?);
    assert!(owner.check_work("a", 1, 480 + WEEK, 480 + WEEK, |_, _| Ok("v2".into()))?);
    let edit = |rev, index, value| {
        owner.change_work("a", rev, Change::Feedback { index, value }, 480 + WEEK)
    };
    assert!(edit(1, 0, Some(Feedback::Unnecessary)).is_err());
    edit(1, 0, Some(Feedback::Missed))?;
    edit(2, 1, Some(Feedback::Unnecessary))?;
    let stats = owner.view()?.metrics(480 + WEEK);
    assert_eq!(
        (stats.checks, stats.notices, stats.missed, stats.unnecessary),
        (2, 1, 1, 1)
    );
    assert!(edit(2, 1, None).is_err());
    edit(3, 1, None)?;
    let state = owner.view()?;
    assert_eq!(state.metrics(480 + WEEK).unnecessary, 0);
    assert_eq!(owner.outbox()?.len(), 1);
    assert_eq!(state.work["a"].checks[1].observed.as_deref(), Some("v2"));
    Ok(())
}

#[test]
fn draft_budget_is_consumed_before_transport_even_after_a_worker_crash() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let owner = account(dir.path())?;
    let other = account(dir.path())?;
    for id in ["draft", "verify", "revoked"] {
        let mut plan = json!({"expires_at":600,"verify":"true"});
        if id != "verify" {
            plan["draft"] = json!({"instruction":"Update","route":"fixed"});
        }
        follow(&owner, id, Some("project"), json!({"response":plan}))?;
    }
    for id in ["draft", "verify", "revoked"] {
        assert!(owner.check_work(id, 1, 480, 480, |_, _| Ok("v2".into()))?);
        assert!(owner.admit_draft(id, 1, 480).is_err());
        assert!(owner.claim_response(id, 1)?);
    }
    owner.change_work("revoked", 1, Change::Revoke, 480)?;
    assert!(other.admit_draft("revoked", 1, 480).is_err());
    assert!(other.admit_draft("revoked", 2, 480).is_err());
    assert!(other.admit_draft("verify", 1, 480).is_err());
    assert!(other.admit_draft("draft", 2, 480).is_err());
    assert!(other.admit_draft("draft", 1, 600).is_err());
    owner.set_policy(
        0,
        Policy {
            vacation_until: Some(490),
            ..Default::default()
        },
        480,
    )?;
    assert!(other.admit_draft("draft", 1, 489).is_err());
    let mut before = owner.view()?.work["draft"].result.clone().unwrap();
    assert_eq!(before.requests, 0);
    let (first, second) = std::thread::scope(|s| {
        let a = s.spawn(|| owner.admit_draft("draft", 1, 490));
        let b = s.spawn(|| other.admit_draft("draft", 1, 490));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_ne!(first.is_ok(), second.is_ok());
    let reopened = account(dir.path())?;
    assert!(reopened.admit_draft("draft", 1, 491).is_err());
    let pending = reopened.view()?.work["draft"].result.clone().unwrap();
    assert_eq!((pending.outcome, pending.requests), (Outcome::Running, 1));
    before.outcome = Outcome::Unknown;
    reopened.finish_response("draft", 1, before)?;
    let receipt = owner.view()?.work["draft"].result.clone().unwrap();
    assert_eq!((receipt.outcome, receipt.requests), (Outcome::Unknown, 1));
    assert!(receipt.input_tokens.is_none());
    assert!(owner.admit_draft("draft", 1, 492).is_err());
    Ok(())
}

#[test]
fn a_quiet_week_or_delayed_client_cannot_consume_an_unread_notice() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let owner = account(dir.path())?;
    let other = account(dir.path())?;
    follow(&owner, "weekly", Some("project"), json!({"weekly":{}}))?;
    let check = |week, version: &str| {
        let due = 480 + week * WEEK;
        owner.check_work("weekly", 1, due, due, |_, _| Ok(version.to_owned()))
    };
    assert!(check(0, "v2")?);
    assert!(check(1, "v2")?);
    assert!(other.view()?.work["weekly"].unread());
    assert!(check(2, "v3")?);
    let seen = |through| other.change_work("weekly", 1, Change::Seen { through }, 480 + 2 * WEEK);
    assert!(seen(4).is_err());
    seen(2)?;
    assert!(owner.view()?.work["weekly"].unread());
    seen(3)?;
    seen(1)?;
    assert!(!owner.view()?.work["weekly"].unread());
    assert!(check(3, "v3")?);
    assert!(!other.view()?.work["weekly"].unread());
    assert_eq!(owner.outbox()?.len(), 2);
    Ok(())
}

#[test]
fn one_simulated_operation_can_be_linked_to_a_closed_file_check() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let owner = account(dir.path())?;
    follow(&owner, "a", Some("project"), json!({}))?;
    assert!(
        owner
            .with_simulation::<()>("a", 1, |_| panic!("not delivered"))
            .is_err()
    );
    assert!(owner.check_work("a", 1, 480, 480, |_, _| Ok("v1".into()))?);
    let mut plan = Plan {
        owner: "owner".into(),
        goal_id: "another".into(),
        goal_revision: 1,
        operation: "op".into(),
        parcel: "p".into(),
        destination: "d".into(),
        input_ref: "v1".into(),
        expires_unix: 999999,
    };
    let link = |plan: Plan| {
        owner.with_simulation("a", 1, |w| {
            w.simulation = Some(plan);
            Ok(())
        })
    };
    assert!(link(plan.clone()).is_err());
    plan.goal_id = "a".into();
    link(plan.clone())?;
    let state = owner.view()?;
    assert!(state.work["a"].active(&state.commitments["a"]));
    plan.operation = "replacement".into();
    assert!(link(plan).is_err());
    assert!(owner.change_work("a", 1, Change::Revoke, 480).is_err());
    owner.with_simulation("a", 1, |work| {
        assert_eq!(work.simulation.as_ref().unwrap().operation, "op");
        work.arrival(1, 481, Some("v2".into()))?;
        work.simulation_closed = true;
        Ok(())
    })?;
    let state = owner.view()?;
    assert!(!state.work["a"].active(&state.commitments["a"]));
    assert_eq!(state.work["a"].checks[0].observed.as_deref(), Some("v1"));
    assert_eq!(state.work["a"].checks[1].observed.as_deref(), Some("v2"));
    assert!(state.work["a"].checks[1].arrival && state.work["a"].unread());
    assert_eq!(owner.outbox()?.len(), 1);
    assert!(
        owner
            .with_simulation("a", 1, |w| w.arrival(1, 482, None))
            .is_err()
    );
    Ok(())
}
