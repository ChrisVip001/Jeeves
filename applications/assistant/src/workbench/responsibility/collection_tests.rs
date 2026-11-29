//! Compose a private weekly report from three read adapters using the reviewed records action.
use super::*;
use chrono::Duration;
use jeeves_protocol::{ResponsibilityDecision, ResponsibilityReview};
use jeeves_tools::{Tool, ToolEffect};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

async fn review(server: &Server, id: &str, payload: Value) -> ResponsibilityReview {
    let tool = reviews::tool(
        Box::new(server.clone()),
        id.into(),
        "Weekly private habitat census".into(),
    );
    let body = (tool.handler)(
        server.tool_ctx(crate::workbench::MAIN_SESSION, None, None),
        payload,
    )
    .await
    .unwrap();
    serde_json::from_str(&body).unwrap()
}

#[tokio::test]
async fn private_census_uses_three_sources_and_only_the_reviewed_occurrence_window() {
    let home = tempfile::tempdir().unwrap();
    let mut server = crate::workbench::open(&jeeves_config::Settings {
        home: home.path().into(),
        ..Default::default()
    })
    .await
    .unwrap();
    let now = DateTime::from_timestamp_millis(Utc::now().timestamp_millis()).unwrap();
    let at = now + Duration::minutes(1);
    let reads = Arc::new(AtomicUsize::new(0));
    let names = [
        "canopy_observations",
        "river_observations",
        "meadow_observations",
    ];
    let mut tools = (*server.host.tools).clone();
    for (index, name) in names.iter().enumerate() {
        let observed = reads.clone();
        tools.register_with_effect(Tool {
            name: (*name).into(), description: "Read collected observations".into(),
            input_schema: json!({"type":"object","additionalProperties":false}),
            handler: Arc::new(move |_,_| {
                observed.fetch_add(1,Ordering::SeqCst);
                Box::pin(async move {
                    let mut rows = vec![
                        json!({"time":(at-Duration::days(7)).to_rfc3339(),"species":"outside"}),
                        json!({"time":(at+Duration::days(1)).to_rfc3339(),"species":"future"}),
                    ];
                    if index != 2 {
                        rows.push(json!({"time":(at-Duration::days(2)).to_rfc3339(),"species":if index==0 {"finch"} else {"otter"},"private":"owner-only"}));
                    }
                    Ok(json!({"observations":rows}).to_string())
                })
            }),
        },ToolEffect::Read);
    }
    server.host.tools = Arc::new(tools);
    let mut plan = json!({"trigger":{"kind":"every","intervalSeconds":604800,"anchor":at.to_rfc3339()},
        "action":{"kind":"records.collect","version":1,"config":{"sources":names.iter().map(|n|json!({
            "label":n,"read":{"tool":n,"args":{}},"rows":"/observations","include":["species"],
            "window":{"field":"time","lookbackSeconds":604800},"emptyIsGap":true
        })).collect::<Vec<_>>()}},"delivery":{"kind":"draft"}});
    for (revision, due) in [(1, at), (2, at + Duration::minutes(1))] {
        let request = if revision == 1 {
            json!({"action":"create","id":"habitat","fields":{"purpose":"Weekly habitat census","plan":plan}})
        } else {
            plan["trigger"]["anchor"] = json!(due.to_rfc3339());
            plan["action"]["config"]["sources"][1]["window"]["lookbackSeconds"] = json!(86400);
            json!({"action":"amend","id":"habitat","expectedRevision":1,"fields":{"plan":plan}})
        };
        let card = review(&server, &format!("census-{revision}"), request).await;
        let presentation = card.presentation.unwrap();
        assert!(presentation.blocked.is_none(), "{:?}", presentation.blocked);
        assert!(
            presentation
                .details
                .iter()
                .any(|line| line.contains("report an evidence gap"))
        );
        assert!(
            presentation
                .details
                .iter()
                .any(|line| line.contains(if revision == 1 {
                    "604800 seconds"
                } else {
                    "86400 seconds"
                }))
        );
        assert_eq!(reads.load(Ordering::SeqCst), 3 * (revision - 1));
        reviews::decide(
            &server,
            ResponsibilityDecision {
                id: card.id,
                accept: true,
            },
        )
        .await
        .unwrap();
        let (first, duplicate) = tokio::join!(tick(&server, due), tick(&server, due));
        first.unwrap();
        duplicate.unwrap();
        let work = admission::take(&server.engine.pool, due.timestamp_millis())
            .await
            .unwrap()
            .unwrap();
        let (sink, _rx) = crate::workbench::EventSink::channel();
        worker::process(&server, &sink, &work).await.unwrap();
        tick(&server, due).await.unwrap();
        assert!(
            admission::take(&server.engine.pool, due.timestamp_millis())
                .await
                .unwrap()
                .is_none()
        );
        let reports = worker::reports(&server, "habitat").await.unwrap().reports;
        assert_eq!(reports.len(), revision);
        let report = &reports[0];
        assert_eq!(report.status, "draft", "{}", report.detail);
        let body = report.body.as_deref().unwrap();
        assert!(body.contains("finch"));
        assert_eq!(body.contains("otter"), revision == 1);
        assert_eq!(body.matches("Evidence gap").count(), revision);
        for leak in ["outside", "future", "owner-only"] {
            assert!(!body.contains(leak));
        }
        let file = home.path().join("engine/inbox.sqlite");
        let reader = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(file)
                .read_only(true),
        )
        .await
        .unwrap();
        let delivered: Vec<String> =
            sqlx::query_scalar("SELECT body FROM documents ORDER BY rowid")
                .fetch_all(&reader)
                .await
                .unwrap();
        assert_eq!(delivered.len(), revision);
        assert_eq!(delivered.last().unwrap(), body);
        assert_eq!(reads.load(Ordering::SeqCst), 3 * revision);
    }
    let (models, chat): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM model_requests),(SELECT count(*) FROM chat_log)",
    )
    .fetch_one(&server.engine.pool)
    .await
    .unwrap();
    assert_eq!((models, chat), (0, 0));
}
