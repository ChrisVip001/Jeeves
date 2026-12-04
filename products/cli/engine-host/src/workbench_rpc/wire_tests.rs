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
    assert_eq!(message.id, 7);
    assert_eq!(message.at, "2026-09-19T16:46:49Z");
    assert!(message.meta.is_none());
}
