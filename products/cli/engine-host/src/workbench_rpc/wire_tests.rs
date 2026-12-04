//! Wire timestamp and transcript projections.
use super::{iso, iso_opt, to_message};
use jeeves_protocol::MessageRole;
use jeeves_state::MessageRow;

fn row(role: &str, meta: Option<&str>) -> MessageRow {
    MessageRow {
        id: 7,
        source: "fixture".into(),
        task_id: None,
        receipt_status: None,
        approval_decisions: None,
        role: role.to_string(),
        content: "hello".to_string(),
        at: "2026-09-19 16:46:49".to_string(),
        meta: meta.map(str::to_string),
    }
}

#[test]
fn sqlite_datetime_goes_out_as_iso_8601_utc() {
    assert_eq!(
        iso("2026-09-19 16:46:49".to_string()),
        "2026-09-19T16:46:49Z"
    );
    assert_eq!(iso_opt(None), None);
    assert_eq!(
        iso_opt(Some("2026-01-02 03:04:05".to_string())),
        Some("2026-01-02T03:04:05Z".to_string())
    );
}

#[test]
fn iso_passes_through_what_it_cannot_parse() {
    for weird in ["", "2026-09-19T16:46:49+08:00", "not a time"] {
        assert_eq!(iso(weird.to_string()), weird);
    }
}

#[test]
fn only_renderable_roles_make_it_into_the_protocol() {
    assert_eq!(
        to_message(row("user", None)).expect("user").role,
        MessageRole::User
    );
    assert_eq!(
        to_message(row("assistant", None)).expect("assistant").role,
        MessageRole::Assistant
    );
    assert!(to_message(row("system", None)).is_none());
    assert!(to_message(row("", None)).is_none());
}

#[test]
fn broken_telemetry_does_not_take_the_message_with_it() {
    let raw = r#"{"gate":null,"graph":null,"iterations":2,"latencyMs":120,
                  "tools":[],"model":"qwen","provider":"dashscope"}"#;
    let meta = to_message(row("assistant", Some(raw)))
        .expect("assistant")
        .meta
        .expect("this telemetry should parse");
    assert_eq!(meta.model.as_deref(), Some("qwen"));
    assert_eq!(meta.iterations, 2);
    assert_eq!(meta.provider.as_deref(), Some("dashscope"));

    let broken = to_message(row("assistant", Some("this is not JSON"))).expect("assistant");
    assert!(broken.meta.is_none());
    assert_eq!(broken.content, "hello");
}

#[test]
fn id_and_timestamp_survive_the_trip() {
    let message = to_message(row("user", None)).expect("user");
    assert_eq!(message.id, "7");
    assert_eq!(message.at, "2026-09-19T16:46:49Z");
    assert!(message.meta.is_none());
}

#[tokio::test]
async fn large_row_ids_survive_paging_and_address_the_exact_memory() -> anyhow::Result<()> {
    use jeeves_protocol::{RequestId, methods};
    use serde_json::{Value, json};

    let home = tempfile::tempdir()?;
    let pool = jeeves_state::open(&home.path().join("state.db")).await?;
    let server = crate::Server::boot(
        pool.clone(),
        jeeves_config::Settings {
            home: home.path().into(),
            provider: "test-unconfigured".into(),
            ..Default::default()
        },
    )
    .await;
    let ids = [
        i64::from(i32::MAX),
        i64::from(i32::MAX) + 1,
        1 << 53,
        (1 << 53) + 1,
        i64::MAX,
    ];
    for id in ids {
        sqlx::query(
            "INSERT INTO chat_log(id,session_id,role,content) VALUES(?,'boundary','user','test')",
        )
        .bind(id)
        .execute(&pool)
        .await?;
        sqlx::query("INSERT INTO facts(id,subject,content) VALUES(?,'boundary',?)")
            .bind(id)
            .bind(id.to_string())
            .execute(&pool)
            .await?;
        sqlx::query("INSERT INTO episodes(id,happened_at,summary) VALUES(?,'2026-01-01',?)")
            .bind(id)
            .bind(id.to_string())
            .execute(&pool)
            .await?;
    }
    let (sink, _) = crate::EventSink::channel();
    let call = async |method: &str, params: Value| match super::route(
        &server,
        method,
        Some(&params),
        &RequestId::Number(1),
        &sink,
        &crate::NoopAssistant,
    )
    .await?
    {
        Some(super::Outcome::Value(value)) => Ok(value),
        _ => panic!("missing response for {method}"),
    };
    let mut cursor = Value::Null;
    for id in ids.iter().rev() {
        let page = call(
            methods::SESSION_MESSAGES,
            json!({"sessionId":"boundary", "limit":1, "cursor":cursor}),
        )
        .await
        .unwrap();
        cursor = page["nextCursor"].clone();
        assert_eq!(page["data"][0]["id"], id.to_string());
        assert_eq!(cursor, page["data"][0]["id"]);
    }
    let expected: Vec<_> = ids.iter().rev().map(i64::to_string).collect();
    for method in [methods::MEMORY_LIST, methods::MEMORY_LIST_EPISODES] {
        let page = call(method, json!({})).await.unwrap();
        let actual: Vec<_> = page["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect();
        assert_eq!(actual, expected);
    }
    let chosen = ids[3].to_string();
    let result = call(
        methods::MEMORY_VALIDITY,
        json!({"factId":chosen,"validUntil":"2000-01-01T00:00:00Z"}),
    )
    .await
    .unwrap();
    assert_eq!(result["changed"], true);
    for id in ids {
        let result = call(methods::MEMORY_PROVENANCE, json!({"factId":id.to_string()}))
            .await
            .unwrap();
        assert_eq!(result["factId"], id.to_string());
        assert_eq!(result["validUntil"].is_string(), id == ids[3]);
    }
    for invalid in [json!(1), json!("01"), json!("9223372036854775808")] {
        let error: jeeves_protocol::ErrorObject =
            call(methods::MEMORY_VALIDITY, json!({"factId":invalid}))
                .await
                .unwrap_err();
        assert_eq!(error.code, jeeves_protocol::codes::INVALID_PARAMS);
    }
    Ok(())
}
