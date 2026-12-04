use super::*;
use jeeves_protocol::{ResponsibilityDecision, ResponsibilityEvent};
use serde_json::json;

async fn test_server(home: &tempfile::TempDir) -> Server {
    crate::workbench::open(&jeeves_config::Settings {
        home: home.path().into(),
        ..Default::default()
    })
    .await
    .unwrap()
}

fn occurrence(now: DateTime<Utc>) -> ResponsibilityEvent {
    serde_json::from_value(json!({
        "source":"inbox","eventType":"received","eventId":"m1","cursor":"one",
        "occurredAt":now.to_rfc3339(),"fields":{"key":"sample"}
    }))
    .unwrap()
}

#[tokio::test]
async fn a_plan_stays_in_review_until_a_human_activates_it() {
    let home = tempfile::tempdir().unwrap();
    let server = test_server(&home).await;
    let tool = reviews::tool(
        Box::new(server.clone()),
        "review-one".into(),
        "Remind me in 30 minutes".into(),
    );
    let ctx = server.tool_ctx(crate::workbench::MAIN_SESSION, None, None);
    let fields = json!({
        "action":"create","id":"remind","fields":{"purpose":"A reminder","plan":{
            "trigger":{"kind":"after","delaySeconds":1800},
            "action":{"kind":"reminder","version":1,"config":{"text":"Take a break"}},
            "delivery":{"kind":"chat"}}}
    });
    (tool.handler)(ctx, fields).await.unwrap();
    assert!(
        list(&server, Utc::now())
            .await
            .unwrap()
            .responsibilities
            .is_empty()
    );
    let before = Utc::now().timestamp_millis();
    reviews::decide(
        &server,
        ResponsibilityDecision {
            id: "review-one".into(),
            accept: true,
        },
    )
    .await
    .unwrap();
    let due: i64 = sqlx::query_scalar(
        "SELECT next_due_ms FROM personal_ops_responsibilities WHERE id='remind'",
    )
    .fetch_one(&server.engine.pool)
    .await
    .unwrap();
    assert!((before + 1_800_000..=Utc::now().timestamp_millis() + 1_800_000).contains(&due));
    let at = DateTime::from_timestamp_millis(due).unwrap();
    let (a, b) = tokio::join!(tick(&server, at), tick(&server, at));
    a.unwrap();
    b.unwrap();
    let (work, duplicate) = tokio::join!(
        admission::take(&server.engine.pool, due),
        admission::take(&server.engine.pool, due),
    );
    let work = match (work.unwrap(), duplicate.unwrap()) {
        (Some(work), None) | (None, Some(work)) => work,
        _ => panic!("Expected one worker to claim the slot"),
    };
    let (sink, _rx) = crate::workbench::EventSink::channel();
    worker::process(&server, &sink, &work).await.unwrap();
    let output: Vec<String> = sqlx::query_scalar("SELECT content FROM chat_log WHERE source=?")
        .bind(work.work.wake_key)
        .fetch_all(&server.engine.pool)
        .await
        .unwrap();
    assert_eq!(output, ["Take a break"]);
    let settled: Option<String> = sqlx::query_scalar(
        "SELECT json_extract(checkpoint,'$.phase.Delivered.id') FROM personal_ops_periodic_runs",
    )
    .fetch_optional(&server.engine.pool)
    .await
    .unwrap();
    assert!(settled.is_some_and(|receipt| receipt.starts_with("chat:")));
}

#[tokio::test]
async fn a_private_digest_stays_in_the_duty_history() {
    let home = tempfile::tempdir().unwrap();
    let mut server = test_server(&home).await;
    let mut tools = (*server.host.tools).clone();
    tools.register_with_effect(
        jeeves_tools::Tool {
            name: "fixture_items".into(),
            description: "Read fixture items".into(),
            input_schema: json!({"type":"object","additionalProperties":false}),
            handler: std::sync::Arc::new(|_, _| {
                Box::pin(async move { Ok(json!({"items":["Open item"]}).to_string()) })
            }),
        },
        jeeves_tools::ToolEffect::Read,
    );
    server.host.tools = std::sync::Arc::new(tools);
    let proposal = reviews::tool(
        Box::new(server.clone()),
        "digest-review".into(),
        "每天早上八点把未完成事项整理成私密草稿。".into(),
    );
    let response = (proposal.handler)(
        server.tool_ctx(crate::workbench::MAIN_SESSION, None, None),
        json!({"action":"create","id":"private-digest","fields":{"purpose":"Private digest","plan":{
            "trigger":{"kind":"cron","expression":"0 8 * * *","timeZone":"Asia/Shanghai"},
            "action":{"kind":"digest","version":1,"config":{
                "sources":[{"label":"Items","tool":"fixture_items","args":{}}],
                "options":{"layout":"list"}}},
            "delivery":{"kind":"draft"}}}}),
    )
    .await
    .unwrap();
    let review: jeeves_protocol::ResponsibilityReview = serde_json::from_str(&response).unwrap();
    assert_eq!(review.presentation.unwrap().delivery, "Private draft");
    assert!(
        list(&server, Utc::now())
            .await
            .unwrap()
            .responsibilities
            .is_empty()
    );
    let preview = sample(&server, review.contract, Utc::now()).await.unwrap();
    assert!(preview.contains("Open item"));
    reviews::decide(
        &server,
        ResponsibilityDecision {
            id: review.id,
            accept: true,
        },
    )
    .await
    .unwrap();
    let due = sqlx::query_scalar(
        "SELECT next_due_ms FROM personal_ops_responsibilities WHERE id='private-digest'",
    )
    .fetch_one(&server.engine.pool)
    .await
    .unwrap();
    let at = DateTime::from_timestamp_millis(due).unwrap();
    tick(&server, at).await.unwrap();
    let work = admission::take(&server.engine.pool, due)
        .await
        .unwrap()
        .unwrap();
    let (sink, _rx) = crate::workbench::EventSink::channel();
    worker::process(&server, &sink, &work).await.unwrap();
    tick(&server, at).await.unwrap();
    let runs = worker::reports(&server, "private-digest")
        .await
        .unwrap()
        .reports;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, "draft");
    assert_eq!(runs[0].body.as_deref(), Some(preview.as_str()));
    let receipt: String = sqlx::query_scalar(
        "SELECT json_extract(checkpoint,'$.phase.Delivered.id') FROM personal_ops_periodic_runs WHERE wake_key=?",
    ).bind(&work.work.wake_key).fetch_one(&server.engine.pool).await.unwrap();
    assert!(runs[0].detail.contains(&receipt));
    let chat_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_log WHERE source=?")
        .bind(&work.work.wake_key)
        .fetch_one(&server.engine.pool)
        .await
        .unwrap();
    assert_eq!(chat_rows, 0);
}

#[tokio::test]
async fn event_admission_preserves_the_cursor_when_a_wake_cannot_commit() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("webhooks.json"),
        br#"{"hooks":[{"name":"inbox","signature":true,"event_type":"received"}]}"#,
    )
    .unwrap();
    let server = test_server(&home).await;
    let now = Utc::now();
    register(&server,serde_json::from_value(json!({
        "id":"event-duty","purpose":"Reaction", "expiresAt":(now+chrono::Duration::days(1)).to_rfc3339(),
        "budget":{"tools":1},"plan":{
            "trigger":{"kind":"event","source":"inbox","eventType":"received"},
            "action":{"kind":"reminder","version":1,"config":{"text":"Received"}},
            "delivery":{"kind":"chat"}}
    })).unwrap(),now-chrono::Duration::milliseconds(100)).await.unwrap();
    sqlx::query("CREATE TRIGGER fail_event BEFORE INSERT ON wake_inbox BEGIN SELECT raise(abort,'fixture'); END").execute(&server.engine.pool).await.unwrap();
    assert!(events::admit(&server, occurrence(now), now).await.is_err());
    let cursor: Option<String> =
        sqlx::query_scalar("SELECT cursor FROM personal_ops_responsibility_event_cursors")
            .fetch_optional(&server.engine.pool)
            .await
            .unwrap();
    assert_eq!(cursor, None);
    sqlx::query("DROP TRIGGER fail_event")
        .execute(&server.engine.pool)
        .await
        .unwrap();
    assert_eq!(
        events::admit(&server, occurrence(now), now)
            .await
            .unwrap()
            .admitted,
        1
    );
    assert!(
        events::admit(&server, occurrence(now), now)
            .await
            .unwrap()
            .duplicate
    );
}

#[tokio::test]
async fn unavailable_model_blocks_a_due_plan_before_any_provider_request() {
    let home = tempfile::tempdir().unwrap();
    let server = test_server(&home).await;
    let now = Utc::now();
    register(
        &server,
        serde_json::from_value(json!({
            "id":"model-draft","purpose":"Produce a private draft",
            "expiresAt":(now+chrono::Duration::hours(1)).to_rfc3339(),
            "budget":{"tokens":500},
            "plan":{
                "trigger":{"kind":"at","at":now.to_rfc3339()},
                "action":{"kind":"model","version":1,"config":{"text":"Summarize"}},
                "delivery":{"kind":"draft"}
            }
        }))
        .unwrap(),
        now,
    )
    .await
    .unwrap();
    tick(&server, now).await.unwrap();
    let work = admission::take(&server.engine.pool, now.timestamp_millis())
        .await
        .unwrap()
        .unwrap();
    let (sink, _rx) = crate::workbench::EventSink::channel();
    worker::process(&server, &sink, &work).await.unwrap();
    let runs = jeeves_state::responsibility_runs::list(&server.engine.pool, "model-draft")
        .await
        .unwrap();
    assert_eq!(runs[0].status, "blocked");
    assert!(runs[0].detail.contains("Set up a model"));
    let requests: i64 = sqlx::query_scalar("SELECT count(*) FROM model_requests")
        .fetch_one(&server.engine.pool)
        .await
        .unwrap();
    assert_eq!(requests, 0);
}

#[tokio::test]
async fn scheduled_records_check_the_latest_signed_observation() {
    let home = tempfile::tempdir().unwrap();
    let server = test_server(&home).await;
    let now = Utc::now();
    std::fs::write(
        home.path().join("webhooks.json"),
        json!({"hooks":[{"name":"observations","event_type":"reading","signature":true,
            "event_fields":{"totalMinor":"integer","currency":"string","variant":"string","reference":"string"}}]})
        .to_string(),
    )
    .unwrap();
    let tool = reviews::tool(
        Box::new(server.clone()),
        "review-snapshot".into(),
        "Check the latest observation every minute and tell me when it is below 1800".into(),
    );
    let plan = json!({
        "trigger":{"kind":"every","intervalSeconds":60},
        "action":{"kind":"records.evaluate","version":1,"config":{
            "all":[{"field":"totalMinor","op":"lt","value":180000},
                {"field":"currency","op":"eq","value":"CNY"},
                {"field":"variant","op":"eq","value":"256 GB"}],
            "include":["reference"],"message":"A reading is below the limit",
            "snapshot":{"source":"observations","eventType":"reading","maxAgeSeconds":180}
        }},
        "delivery":{"kind":"chat"}
    });
    let ctx = server.tool_ctx(crate::workbench::MAIN_SESSION, None, None);
    (tool.handler)(
        ctx,
        json!({"action":"create","id":"check-reading","fields":{"purpose":"Check a reading","plan":plan}}),
    )
    .await
    .unwrap();
    reviews::decide(
        &server,
        ResponsibilityDecision {
            id: "review-snapshot".into(),
            accept: true,
        },
    )
    .await
    .unwrap();
    let (sink, _rx) = crate::workbench::EventSink::channel();
    let mut due: i64 = sqlx::query_scalar(
        "SELECT next_due_ms FROM personal_ops_responsibilities WHERE id='check-reading'",
    )
    .fetch_one(&server.engine.pool)
    .await
    .unwrap();
    for (event_id, previous_cursor, value, variant, expected) in [
        ("at-limit", None, 180000, "256 GB", "skipped"),
        (
            "below-limit",
            Some("at-limit"),
            179999,
            "256 GB",
            "confirmed",
        ),
        (
            "old-limit-only",
            Some("below-limit"),
            175000,
            "256 GB",
            "skipped",
        ),
        (
            "wrong-variant",
            Some("old-limit-only"),
            159999,
            "128 GB",
            "skipped",
        ),
        (
            "new-match",
            Some("wrong-variant"),
            169999,
            "256 GB",
            "confirmed",
        ),
    ] {
        if event_id == "old-limit-only" {
            let mut revised = serde_json::to_value(
                list(&server, now).await.unwrap().responsibilities[0]
                    .contract
                    .plan
                    .as_ref()
                    .unwrap(),
            )
            .unwrap();
            revised["action"]["config"]["all"][0]["value"] = json!(170000);
            let proposal = reviews::tool(
                Box::new(server.clone()),
                "new-limit".into(),
                "Lower the limit to 1700".into(),
            );
            (proposal.handler)(server.tool_ctx(crate::workbench::MAIN_SESSION, None, None), json!({
                "action":"amend","id":"check-reading","expectedRevision":1,"fields":{"plan":revised}
            })).await.unwrap();
            reviews::decide(
                &server,
                ResponsibilityDecision {
                    id: "new-limit".into(),
                    accept: true,
                },
            )
            .await
            .unwrap();
        }
        let event = serde_json::from_value(json!({
            "source":"observations","eventType":"reading","eventId":event_id,
            "cursor":event_id,"previousCursor":previous_cursor,"occurredAt":now.to_rfc3339(),
            "fields":{"totalMinor":value,"currency":"CNY","variant":variant,"reference":"signed-receipt"}
        }))
        .unwrap();
        let event_receipt = events::admit(&server, event, now).await.unwrap();
        assert_eq!(event_receipt.admitted, 0);
        tick(&server, DateTime::from_timestamp_millis(due).unwrap())
            .await
            .unwrap();
        let work = admission::take(&server.engine.pool, due)
            .await
            .unwrap()
            .unwrap();
        worker::process(&server, &sink, &work).await.unwrap();
        let result = worker::reports(&server, "check-reading").await.unwrap();
        let run = result.reports.first().unwrap();
        assert_eq!(run.status, expected);
        if expected == "confirmed" {
            let body = run.body.as_deref().unwrap();
            assert!(
                body.contains("signed-receipt")
                    && body.contains(&format!("observations/reading/{event_id}"))
            );
        }
        tick(&server, DateTime::from_timestamp_millis(due).unwrap())
            .await
            .unwrap();
        assert!(
            admission::take(&server.engine.pool, due)
                .await
                .unwrap()
                .is_none()
        );
        due += 60_000;
    }
    let reports = worker::reports(&server, "check-reading")
        .await
        .unwrap()
        .reports;
    assert_eq!(reports.len(), 5);
    let deliveries: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM chat_log WHERE source LIKE 'responsibility:check-reading:%'",
    )
    .fetch_one(&server.engine.pool)
    .await
    .unwrap();
    assert_eq!(deliveries, 2);
    let calls: i64 = sqlx::query_scalar("SELECT count(*) FROM model_requests")
        .fetch_one(&server.engine.pool)
        .await
        .unwrap();
    assert_eq!(calls, 0);
}

#[test]
fn the_catalog_exposes_fetch_and_read_tools_without_hardcoded_sources() {
    let catalog = super::action::catalog();
    let kinds: Vec<&str> = catalog
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"fetch"), "generic fetch must be available");
    assert!(
        !kinds.contains(&"morningBriefing") && !kinds.contains(&"productQuote"),
        "bundled duties must stay out of the action catalog"
    );
}

#[test]
fn digest_review_shows_the_reads_behind_each_label() {
    let config = json!({
        "sources":[
            {"label":"Recent mail","tool":"email_read","args":{"limit":5}},
            {"label":"Calendar","tool":"calendar_list","args":{"limit":10}}
        ],
        "options":{"layout":"list"}
    });
    let adapter = super::action::find(&jeeves_protocol::ResponsibilityAction {
        kind: "digest".into(),
        version: 1,
        config: config.clone(),
    })
    .unwrap();
    let details = (adapter.describe)(&config).unwrap();
    assert!(details.contains(&r#"Recent mail: email_read {"limit":5}"#.into()));
    assert!(details.contains(&r#"Calendar: calendar_list {"limit":10}"#.into()));
}

#[test]
fn digest_rejects_hardcoded_named_sources() {
    let adapter = super::action::find(&jeeves_protocol::ResponsibilityAction {
        kind: "digest".into(),
        version: 1,
        config: json!({}),
    })
    .unwrap();
    for named in ["openTasks", "calendar", "unreadMail"] {
        let config = json!({
            "sources": [named],
            "options": {"layout": "list"}
        });
        assert!(
            (adapter.describe)(&config).is_err(),
            "named source {named} should be rejected"
        );
    }
}

#[test]
fn records_accept_a_generic_fetch_source_as_its_record() {
    let with_source = json!({
        "all":[{"field":"price","op":"lt","value":100}],
        "include":["price"],
        "message":"Below target",
        "source":{"tool":"web_search","args":{"query":"price"}}
    });
    let details = (super::records::ADAPTER.describe)(&with_source).unwrap();
    assert!(details.iter().any(|line| line.contains("web_search")));

    let both_sources = json!({
        "all":[{"field":"price","op":"lt","value":100}],
        "include":["price"],
        "message":"Below target",
        "source":{"tool":"web_search","args":{"query":"price"}},
        "snapshot":{"source":"inbox","eventType":"received","maxAgeSeconds":3600}
    });
    assert!(
        (super::records::ADAPTER.describe)(&both_sources).is_err(),
        "mutually exclusive sources must be rejected"
    );
}

#[test]
fn a_cron_slot_is_on_the_minute_regardless_of_approval_time() {
    let approved: DateTime<Utc> = "2030-08-06T00:17:34.567Z".parse().unwrap();
    let expected: DateTime<Utc> = "2030-08-06T07:00:00Z".parse().unwrap();
    let trigger = jeeves_protocol::ResponsibilityTrigger::Cron {
        expression: "0 15 * * *".into(),
        time_zone: "Asia/Shanghai".into(),
    };
    assert_eq!(
        trigger::first(&trigger, approved).unwrap(),
        Some(expected.timestamp_millis())
    );
}

#[tokio::test]
async fn reviewing_an_installed_skill_pins_the_exact_text_until_the_owner_accepts() {
    let home = tempfile::tempdir().unwrap();
    let server = test_server(&home).await;
    server.install_provider(jeeves_model::Resolved {
        vision: false,
        provider_id: "mock".into(),
        client: std::sync::Arc::new(jeeves_model::mock::Mock::new(vec![])),
        model: "mock".into(),
        small_model: "mock".into(),
        context_window: jeeves_model::DEFAULT_CONTEXT_WINDOW,
    });
    let skill = |body: &str| format!("---\nname: digest\ndescription: Daily digest\n---\n{body}");
    jeeves_memory::skills::install_from_text(home.path(), &skill("First revision")).unwrap();
    let change = reviews::tool(
        Box::new(server.clone()),
        "first-review".into(),
        "Daily digest".into(),
    );
    (change.handler)(server.tool_ctx(crate::MAIN_SESSION, None, None), json!({
        "action":"create", "id":"digest", "fields":{"purpose":"A daily draft","plan":{
          "trigger":{"kind":"cron","expression":"0 8 * * *","timeZone":"UTC"},
          "action":{"kind":"model","version":1,"config":{"text":"Draft a digest","skill":"digest"}},
          "delivery":{"kind":"draft"}
        }}
    })).await.unwrap();
    let decide =
        |id: String, accept| reviews::decide(&server, ResponsibilityDecision { id, accept });
    decide("first-review".into(), true).await.unwrap();
    let path = home.path().join("skills/digest/SKILL.md");
    std::fs::write(&path, skill("Second revision")).unwrap();
    let active = || async {
        list(&server, Utc::now())
            .await
            .unwrap()
            .responsibilities
            .remove(0)
    };
    let duty = active().await;
    let body = |d: &jeeves_protocol::ResponsibilityView| {
        d.contract.plan.as_ref().unwrap().action.config["skillSnapshot"]["body"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(body(&duty), "First revision");
    let request =
        || async {
            let tool = reviews::tool(
                Box::new(server.clone()),
                jeeves_runtime::turn_lifecycle::new_turn_id(),
                "Update the digest skill".into(),
            );
            let text = (tool.handler)(server.tool_ctx(crate::MAIN_SESSION, None, None), json!({
            "action":"amend","id":"digest","expectedRevision":duty.revision,"refreshSkill":true
        })).await?;
            Ok::<serde_json::Value, anyhow::Error>(serde_json::from_str(&text)?)
        };
    let pending = request().await.unwrap();
    assert_eq!(body(&active().await), "First revision");
    decide(pending["id"].as_str().unwrap().into(), false)
        .await
        .unwrap();
    assert_eq!(body(&active().await), "First revision");
    let pending = request().await.unwrap();
    std::fs::write(path, skill("Third revision")).unwrap();
    decide(pending["id"].as_str().unwrap().into(), true)
        .await
        .unwrap();
    assert_eq!(body(&active().await), "Second revision");
    assert!(request().await.is_err());
}
