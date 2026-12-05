use super::*;
use chrono::{Duration, Local};
use jeeves_protocol::codes;
use jeeves_runtime::notify::{Notifier, NotifyEvent};
use jeeves_state::WakeInbox;
use serde_json::json;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

#[derive(Default)]
struct Notices(Mutex<Vec<String>>);

impl Notifier for Notices {
    fn notify(&self, event: NotifyEvent) {
        if let NotifyEvent::ScheduleRan { name, status, .. } = event {
            self.0.lock().unwrap().push(format!("{name}/{status}"));
        }
    }
}

async fn boot(home: &TempDir, notices: Arc<Notices>) -> Server {
    let pool = jeeves_state::open(&home.path().join("state.db"))
        .await
        .unwrap();
    let mut server = crate::boot_assistant(
        pool,
        jeeves_config::Settings {
            home: home.path().to_owned(),
            ..Default::default()
        },
    )
    .await;
    server.host.notifier = Some(notices);
    server
}

fn start() -> DateTime<Utc> {
    "2030-02-05T12:00:00Z".parse().unwrap()
}

fn contract() -> ResponsibilityContract {
    serde_json::from_value(json!({
        "id":"weekly", "purpose":"Prepare the fixture report", "sources":["fixture:notes"],
        "cron":"* * * * *", "expiresAt":"2030-02-05T12:05:00Z",
        "budget":{"tokens":200,"tools":2}
    }))
    .unwrap()
}

fn pause(paused: bool) -> ResponsibilitySetPausedParams {
    ResponsibilitySetPausedParams {
        id: "weekly".into(),
        paused,
    }
}

#[tokio::test]
async fn invalid_contract_is_rejected_before_any_write() {
    let home = tempfile::tempdir().unwrap();
    let server = boot(&home, Default::default()).await;
    for (field, bad) in [
        ("budget", json!({"tokens":100,"tools":0})),
        ("budget", json!({"wallMs":-1})),
        ("budget", json!({})),
        ("cron", json!("60 * * * *")),
        ("expiresAt", json!("2030-02-05T12:00:00Z")),
        ("expiresAt", json!("next Friday")),
        ("purpose", json!(" ")),
        ("id", json!("bad/id")),
        ("sources", json!(["notes", " "])),
    ] {
        let mut wire = serde_json::to_value(contract()).unwrap();
        wire[field] = bad;
        let request = serde_json::from_value(wire).unwrap();
        assert_eq!(
            register(&server, request, start()).await.unwrap_err().code,
            codes::INVALID_PARAMS,
            "{field}"
        );
    }
    assert!(
        list(&server, start())
            .await
            .unwrap()
            .responsibilities
            .is_empty()
    );
    register(&server, contract(), start()).await.unwrap();
    let mut other = contract();
    other.purpose = "replacement".into();
    assert_eq!(
        register(&server, other, start()).await.unwrap_err().code,
        codes::INVALID_PARAMS
    );
    let stored = list(&server, start()).await.unwrap().responsibilities;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].contract.purpose, contract().purpose);
}

#[tokio::test]
async fn legacy_contract_fields_are_rejected_and_expired_plan_is_not_registered() {
    let home = tempfile::tempdir().unwrap();
    let server = boot(&home, Default::default()).await;
    let now = start();
    let mut legacy = contract();
    legacy.sources = vec!["https://example.org/report".into()];
    legacy.weekly_report = Some(jeeves_protocol::FeishuWeeklyReport {
        task_id: "research".into(),
        recipient: "group".into(),
    });
    assert_eq!(
        prepare(legacy, now).unwrap_err().code,
        codes::INVALID_PARAMS
    );

    let mut request: ResponsibilityContract = serde_json::from_value(json!({
        "id":"research-summary",
        "purpose":"Prepare the fixture report",
        "expiresAt":"2030-02-05T12:05:00Z",
        "budget":{"tokens":200,"tools":2},
        "plan":{
            "trigger":{"kind":"cron","expression":"* * * * *","timeZone":"UTC"},
            "action":{"kind":"verifiedSummary","version":1,"config":{
                "taskId":"research","sources":["https://example.org/report"],"lookbackDays":7
            }},
            "delivery":{"kind":"chat"}
        }
    }))
    .unwrap();
    let reviewed = prepare(request.clone(), now).unwrap();
    assert!(reviewed.plan.is_some());
    request.expires_at = (now + Duration::minutes(4)).to_rfc3339();
    let stored = register(&server, reviewed, now + Duration::minutes(5)).await;
    assert_eq!(stored.unwrap_err().code, codes::INVALID_PARAMS);
    assert!(
        Responsibilities(&server.engine.pool)
            .list()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn concurrent_claim_restart_pause_and_expiry_respect_the_human_contract() {
    let home = tempfile::tempdir().unwrap();
    let notices = Arc::new(Notices::default());
    let now = start();
    {
        let server = boot(&home, notices.clone()).await;
        register(&server, contract(), now).await.unwrap();
        let (a, b) = tokio::join!(tick(&server, now), tick(&server, now));
        a.unwrap();
        b.unwrap();
        let pending = WakeInbox::new(server.engine.pool.clone())
            .pending()
            .await
            .unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].payload, contract().purpose);
        assert_eq!(pending[0].target_task, "responsibility:weekly");
        server.engine.pool.close().await;
    }
    let server = boot(&home, notices.clone()).await;
    let inbox = WakeInbox::new(server.engine.pool.clone());
    tick(&server, now + Duration::seconds(20)).await.unwrap();
    assert_eq!(inbox.pending().await.unwrap().len(), 1);
    for _ in 0..2 {
        set_paused(&server, pause(true), now).await.unwrap();
    }
    server.engine.pool.close().await;
    let server = boot(&home, notices.clone()).await;
    let inbox = WakeInbox::new(server.engine.pool.clone());
    let minute = |n| now + Duration::minutes(n);
    tick(&server, minute(1)).await.unwrap();
    assert!(inbox.pending().await.unwrap().is_empty());
    assert_eq!(inbox.needs_reconcile().await.unwrap().len(), 1);
    set_paused(&server, pause(false), minute(2)).await.unwrap();
    tick(&server, minute(1)).await.unwrap();
    assert!(inbox.pending().await.unwrap().is_empty());
    tick(&server, minute(3)).await.unwrap();
    tick(&server, minute(2)).await.unwrap();
    assert_eq!(inbox.pending().await.unwrap().len(), 1);
    tick(&server, minute(5)).await.unwrap();
    tick(&server, minute(6)).await.unwrap();
    assert!(inbox.pending().await.unwrap().is_empty());
    assert_eq!(inbox.needs_reconcile().await.unwrap().len(), 2);
    assert!(set_paused(&server, pause(false), minute(6)).await.is_err());
    let stored = list(&server, minute(6)).await.unwrap().responsibilities;
    assert_eq!(stored[0].status, ResponsibilityStatus::Expired);
    assert_eq!(stored[0].last_due_at, Some(minute(3).to_rfc3339()));
    assert_eq!(
        *notices.0.lock().unwrap(),
        [
            "responsibility:weekly/paused",
            "responsibility:weekly/expired"
        ]
    );
}

#[tokio::test]
async fn first_tick_after_downtime_expires_old_work_and_only_claims_matching_duties() {
    use chrono::Timelike;
    let home = tempfile::tempdir().unwrap();
    let notices = Arc::new(Notices::default());
    let now = start();
    let restart = now + Duration::minutes(7);
    {
        let server = boot(&home, notices.clone()).await;
        register(&server, contract(), now).await.unwrap();
        tick(&server, now).await.unwrap();
        let mut continuing = contract();
        continuing.id = "other".into();
        continuing.expires_at = (restart + Duration::hours(1)).to_rfc3339();
        let next = (restart + Duration::minutes(1)).with_timezone(&Local);
        continuing.cron = format!("{} * * * *", next.minute());
        register(&server, continuing, now).await.unwrap();
        server.engine.pool.close().await;
    }
    let server = boot(&home, notices.clone()).await;
    tick(&server, restart).await.unwrap();
    let inbox = WakeInbox::new(server.engine.pool.clone());
    assert!(inbox.pending().await.unwrap().is_empty());
    let held = inbox.needs_reconcile().await.unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].target_task, "responsibility:weekly");
    tick(&server, restart + Duration::minutes(1)).await.unwrap();
    let pending = inbox.pending().await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].target_task, "responsibility:other");
    assert_eq!(
        *notices.0.lock().unwrap(),
        ["responsibility:weekly/expired"]
    );
}

#[tokio::test]
async fn an_unobserved_declaration_records_one_wake_without_acquiring_an_action() {
    let home = tempfile::tempdir().unwrap();
    let server = boot(&home, Default::default()).await;
    let mut duty = contract();
    let now = start();
    let due = now + Duration::minutes(1);
    use chrono::Timelike;
    duty.cron = format!("{} * * * *", due.with_timezone(&Local).minute());
    register(&server, duty, now).await.unwrap();
    let late = due + Duration::minutes(1);
    for _ in 0..2 {
        tick(&server, late).await.unwrap();
    }
    let rows: Vec<(String, Option<i64>)> = sqlx::query_as("SELECT payload,due_ms FROM wake_inbox")
        .fetch_all(&server.engine.pool)
        .await
        .unwrap();
    assert_eq!(rows, [(contract().purpose, Some(due.timestamp_millis()))]);
    assert!(
        admission::take(&server.engine.pool, late.timestamp_millis())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn an_unknown_clock_version_holds_its_wakes_and_other_timers_continue() {
    let home = tempfile::tempdir().unwrap();
    let server = boot(&home, Default::default()).await;
    let now = start();
    for id in ["broken", "ready"] {
        let mut duty = contract();
        duty.id = id.into();
        register(&server, duty, now).await.unwrap();
    }
    sqlx::query("UPDATE personal_ops_responsibilities SET plan_json='{\"trigger\":{\"kind\":\"futureClock\"}}' WHERE id='broken'")
        .execute(&server.engine.pool).await.unwrap();
    tick(&server, now).await.unwrap();
    let states: Vec<(String, String)> =
        sqlx::query_as("SELECT id,status FROM personal_ops_responsibilities ORDER BY id")
            .fetch_all(&server.engine.pool)
            .await
            .unwrap();
    assert_eq!(
        states,
        [
            ("broken".into(), "paused".into()),
            ("ready".into(), "active".into())
        ]
    );
    let duties = list(&server, now).await.unwrap().responsibilities;
    assert!(
        duties[0]
            .migration_note
            .as_ref()
            .unwrap()
            .contains("schedule")
    );
    assert!(duties[0].contract.plan.is_none());
    let wakes = WakeInbox::new(server.engine.pool.clone())
        .pending()
        .await
        .unwrap();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].target_task, "responsibility:ready");
}

#[tokio::test]
async fn failed_wake_insert_rolls_back_the_claim_for_retry() {
    let home = tempfile::tempdir().unwrap();
    let server = boot(&home, Default::default()).await;
    register(&server, contract(), start()).await.unwrap();
    sqlx::query("CREATE TRIGGER fail_wake BEFORE INSERT ON wake_inbox BEGIN SELECT RAISE(ABORT, 'fixture failure'); END").execute(&server.engine.pool).await.unwrap();
    assert!(tick(&server, start()).await.is_err());
    assert_eq!(
        list(&server, start()).await.unwrap().responsibilities[0].last_due_at,
        None
    );
    sqlx::query("DROP TRIGGER fail_wake")
        .execute(&server.engine.pool)
        .await
        .unwrap();
    tick(&server, start()).await.unwrap();
    assert_eq!(
        WakeInbox::new(server.engine.pool.clone())
            .pending()
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn editing_fences_the_old_clock_and_preserves_each_claimed_revision() {
    let home = tempfile::tempdir().unwrap();
    let server = boot(&home, Default::default()).await;
    let now = start();
    let first = register(&server, contract(), now).await.unwrap();
    tick(&server, now).await.unwrap();
    let mut changed = first.contract;
    changed.purpose = "New purpose".into();
    let edit = jeeves_protocol::ResponsibilityAmendParams {
        expected_revision: first.revision,
        contract: changed,
    };
    let (a, b) = tokio::join!(amend(&server, edit.clone(), now), amend(&server, edit, now));
    assert_ne!(a.is_ok(), b.is_ok());
    let later = now + Duration::minutes(1);
    assert!(
        !jeeves_state::responsibility_clock::admit(
            &server.engine.pool,
            jeeves_state::responsibility_clock::Claim {
                id: "weekly",
                revision: 1,
                due: later.timestamp_millis(),
                selected: later.timestamp_millis(),
                now: later.timestamp_millis(),
                next: None,
                recent: true,
            }
        )
        .await
        .unwrap()
    );
    tick(&server, later).await.unwrap();
    let rows:Vec<(String,i32,String)>=sqlx::query_as("SELECT w.state,h.revision,json_extract(h.definition,'$.purpose') FROM wake_inbox w JOIN personal_ops_responsibility_revisions h ON w.target_task='responsibility:' || h.responsibility_id AND w.responsibility_revision=h.revision ORDER BY w.rowid")
        .fetch_all(&server.engine.pool).await.unwrap();
    assert_eq!(
        rows,
        vec![
            ("reconcile".into(), 1, contract().purpose),
            ("pending".into(), 2, "New purpose".into())
        ]
    );
}

#[tokio::test]
async fn private_digest_previews_do_not_consume_the_chat_delivery() {
    let home = tempfile::tempdir().unwrap();
    let mut server = boot(&home, Default::default()).await;
    let mut tools = (*server.host.tools).clone();
    tools.register_with_effect(
        jeeves_tools::Tool {
            name: "fixture_items".into(),
            description: "Read fixture items".into(),
            input_schema: json!({"type":"object","additionalProperties":false}),
            handler: Arc::new(|_, _| Box::pin(async move { Ok(json!({"items":[]}).to_string()) })),
        },
        jeeves_tools::ToolEffect::Read,
    );
    server.host.tools = Arc::new(tools);
    let p: ResponsibilityContract = serde_json::from_value(json!({
        "id":"weekly","purpose":"Prepare the fixture report",
        "expiresAt":"2030-02-05T12:05:00Z","budget":{"tokens":200,"tools":2},
        "plan":{
            "trigger":{"kind":"cron","expression":"* * * * *","timeZone":"Asia/Shanghai"},
            "action":{"kind":"digest","version":1,"config":{
                "sources":[{"label":"Items","tool":"fixture_items","args":{}}],
                "options":{"layout":"paragraphs"}}},
            "delivery":{"kind":"chat"}
        }
    }))
    .unwrap();
    for _ in 0..2 {
        assert!(
            sample(&server, p.clone(), start())
                .await
                .unwrap()
                .contains("No matches")
        );
    }
    assert!(
        list(&server, start())
            .await
            .unwrap()
            .responsibilities
            .is_empty()
    );
    register(&server, p, start()).await.unwrap();
    let due: i64 = sqlx::query_scalar(
        "SELECT next_due_ms FROM personal_ops_responsibilities WHERE id='weekly'",
    )
    .fetch_one(&server.engine.pool)
    .await
    .unwrap();
    let at = DateTime::from_timestamp_millis(due).unwrap();
    tick(&server, at).await.unwrap();
    let w = admission::take(&server.engine.pool, due)
        .await
        .unwrap()
        .unwrap();
    let (sink, _rx) = crate::workbench::EventSink::channel();
    worker::process(&server, &sink, &w).await.unwrap();
    tick(&server, at).await.unwrap();
    assert!(
        admission::take(&server.engine.pool, due)
            .await
            .unwrap()
            .is_none()
    );
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT content FROM chat_log WHERE session_id='jeeves-main' AND source=?",
    )
    .bind(w.work.wake_key)
    .fetch_all(&server.engine.pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].contains("No matches"));
}

#[tokio::test]
async fn chat_tool_only_proposes_and_each_human_decision_is_bound_to_a_review() {
    let home = tempfile::tempdir().unwrap();
    let mut server = boot(&home, Default::default()).await;
    let mut tools = (*server.host.tools).clone();
    tools.register_with_effect(
        jeeves_tools::Tool {
            name: "fixture_items".into(),
            description: "Read fixture items".into(),
            input_schema: json!({"type":"object","additionalProperties":false}),
            handler: Arc::new(|_, _| Box::pin(async move { Ok(json!({"items":[]}).to_string()) })),
        },
        jeeves_tools::ToolEffect::Read,
    );
    server.host.tools = Arc::new(tools);
    let now = Utc::now();
    let ctx = server.tool_ctx("jeeves-main", None, None);
    let create = reviews::tool(Box::new(server.clone()), "turn-a".into(), "只看条目".into());
    let plan = |expression: &str| {
        json!({
            "trigger":{"kind":"cron","expression":expression,"timeZone":"Asia/Shanghai"},
            "action":{"kind":"digest","version":1,"config":{
                "sources":[{"label":"Items","tool":"fixture_items","args":{}}],
                "options":{"layout":"list"}}},
            "delivery":{"kind":"chat"}
        })
    };
    (create.handler)(
        ctx.clone(),
        json!({"action":"create","id":"my-items","fields":{"purpose":"我的事项","plan":plan("0 10 * * *")}}),
    )
    .await
    .unwrap();
    assert!(
        list(&server, now)
            .await
            .unwrap()
            .responsibilities
            .is_empty()
    );
    for (turn, action, rev) in [
        ("turn-a", "create", 0),
        ("turn-b", "amend", 1),
        ("turn-c", "pause", 2),
    ] {
        if rev > 0 {
            let tool = reviews::tool(Box::new(server.clone()), turn.into(), "用户的新要求".into());
            let mut request = json!({"action":action,"id":"my-items","expectedRevision":rev});
            if rev == 1 {
                request["fields"] = json!({"plan":plan("0 11 * * *")});
            }
            (tool.handler)(ctx.clone(), request).await.unwrap();
        }
        let pending = reviews::list(&server).await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].expected_revision, rev);
        let answer = jeeves_protocol::ResponsibilityDecision {
            id: turn.into(),
            accept: true,
        };
        assert!(reviews::decide(&server, answer.clone()).await.unwrap());
        assert!(reviews::decide(&server, answer).await.is_err());
    }
    let row = list(&server, now).await.unwrap().responsibilities.remove(0);
    assert_eq!(row.status, ResponsibilityStatus::Paused);
    assert_eq!(
        serde_json::to_value(row.contract.plan.unwrap().trigger).unwrap()["expression"],
        "0 11 * * *"
    );
    assert_eq!(row.revision, 3);
}

/// Advance the isolated Web smoke's database through the production clock and worker.
#[tokio::test]
#[ignore = "invoked by just smoke-recurring-work with the Web runtime stopped"]
async fn advance_web_fixture_clock() -> anyhow::Result<()> {
    let home = std::path::PathBuf::from(std::env::var("RECURRING_SMOKE_HOME")?).canonicalize()?;
    anyhow::ensure!(home.starts_with(std::env::temp_dir().canonicalize()?));
    let instant: DateTime<Utc> = std::fs::read_to_string(home.join("fixture-clock"))?
        .trim()
        .parse()?;
    let host = crate::workbench::open(&jeeves_config::Settings {
        home,
        ..Default::default()
    })
    .await?;
    let (sink, _rx) = crate::workbench::EventSink::channel();
    tick(&host, instant).await?;
    while let Some(work) = admission::take(&host.engine.pool, instant.timestamp_millis()).await? {
        worker::process(&host, &sink, &work).await?;
    }
    Ok(())
}
