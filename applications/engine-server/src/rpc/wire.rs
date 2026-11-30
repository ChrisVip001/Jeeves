//! Wire conversions shared by the route files.
use jeeves_engine_host::workbench::narrow;
use jeeves_protocol::MessageRole;

pub(super) fn to_fact(row: jeeves_state::FactRow) -> jeeves_protocol::Fact {
    jeeves_protocol::Fact {
        id: narrow(row.id),
        subject: row.subject,
        content: row.content,
        source: row.source,
        kind: row.kind,
        created_at: iso_opt(row.created_at),
    }
}

pub(super) fn to_episode(row: jeeves_state::EpisodeRow) -> jeeves_protocol::Episode {
    jeeves_protocol::Episode {
        id: narrow(row.id),
        happened_at: row.happened_at,
        summary: row.summary,
        created_at: iso_opt(row.created_at),
    }
}

pub(super) fn to_session(row: jeeves_state::SessionRow) -> jeeves_protocol::SessionSummary {
    jeeves_protocol::SessionSummary {
        id: row.id,
        title: row.title,
        messages: narrow(row.messages),
        started_at: iso_opt(row.started_at),
        last_at: iso_opt(row.last_at),
        cwd: row.cwd,
    }
}

/// One row of `chat_log` → one protocol message.
///
/// Returns an `Option`: `MessageRole` is a closed set; roles it cannot recognize are **not carried
/// into the protocol** (forcing a value in would be a lie, and would waste the frontend's exhaustive `switch`).
pub(super) fn to_message(row: jeeves_state::MessageRow) -> Option<jeeves_protocol::Message> {
    let role = match row.role.as_str() {
        "user" => MessageRole::User,
        "assistant" => MessageRole::Assistant,
        _ => return None,
    };
    Some(jeeves_protocol::Message {
        id: narrow(row.id),
        source: match row.source.as_str() {
            "task_decision" | "task_completion" => Some(row.source),
            key if key.starts_with("responsibility:") => Some(row.source),
            _ => None,
        },
        task_id: row.task_id,
        receipt_status: row.receipt_status,
        #[cfg(feature = "assistant")]
        approval_decisions: jeeves_assistant::completion_delivery::approval_decisions(
            row.approval_decisions,
        ),
        #[cfg(not(feature = "assistant"))]
        approval_decisions: jeeves_engine_host::workbench::headless::approval_decisions(
            row.approval_decisions,
        ),
        role,
        content: row.content,
        at: iso(row.at),
        meta: row
            .meta
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok()),
    })
}

/// SQLite's `datetime('now')` → the ISO 8601 the protocol wants.
///
/// The db stores `2026-09-19 16:46:49`: UTC, but without a timezone marker and not ISO's `T`
/// separator. When a browser gets it, `new Date("2026-09-19 16:46:49")` is treated as **local time** —
/// in UTC+8 a full 8-hour shift. So `Z` is appended at this outlet, making it an unambiguous instant.
/// **The conversion happens only here**: what is stored stays untouched; everything going out is ISO.
///
/// `datetime('now')` is itself UTC, so appending `Z` is correct, not a guess.
///
/// Unrecognizable input is returned as-is — only a formatting layer; it must not be able to make the whole method error out.
pub(super) fn iso(at: String) -> String {
    chrono::NaiveDateTime::parse_from_str(&at, "%Y-%m-%d %H:%M:%S")
        .map(|naive| {
            naive
                .and_utc()
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        })
        .unwrap_or(at)
}

/// See `iso`. These time columns are nullable in the db.
pub(super) fn iso_opt(at: Option<String>) -> Option<String> {
    at.map(iso)
}
