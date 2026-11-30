//! Read-only polling for explicitly opted-in task input conditions. It can only release
//! an existing durable wait, never create a task, send mail or widen permissions.
mod rpc;
use crate::host::AssistantHost;
use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use jeeves_state::external_waits::{ExternalWaits, InputCondition};
use serde_json::{Value, json};

pub enum ConnectorWait {
    Email,
    Calendar,
}

pub fn kind(source: &str, key: &str) -> Option<ConnectorWait> {
    match (source, key) {
        ("connector:email", "new-unread") => Some(ConnectorWait::Email),
        ("connector:calendar", "upcoming-15m") => Some(ConnectorWait::Calendar),
        _ => None,
    }
}

pub fn calendar_candidate(
    events: &[jeeves_connector::calendar::CalendarEvent],
    now: DateTime<Utc>,
) -> Option<Value> {
    let end = now + Duration::minutes(15);
    events
        .iter()
        .filter(|e| !e.all_day)
        .filter_map(|e| {
            let start = DateTime::parse_from_rfc3339(&e.start)
                .expect("calendar event start is RFC3339")
                .with_timezone(&Utc);
            (start >= now && start <= end).then_some((start, &e.uid))
        })
        .min_by_key(|(start, _)| *start)
        .map(|(start, uid)| json!({"uid":uid,"start":start.to_rfc3339()}))
}

pub async fn poll<H: AssistantHost + ?Sized>(
    host: &H,
    rows: &ExternalWaits,
    condition: &InputCondition,
    kind: ConnectorWait,
) -> Result<bool> {
    static POLLS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let Ok(_permit) = POLLS.try_acquire() else {
        return Ok(false);
    };
    let home = host.settings().home;
    let config = jeeves_connector::config::load(&home)?;
    let data = match kind {
        ConnectorWait::Email => {
            let config = config.email.context("email is not configured")?;
            let digest = jeeves_state::ledger::digest_of(
                format!(
                    "{}:{}:{:?}:{}:{}",
                    config.imap.host,
                    config.imap.port,
                    config.imap.security,
                    config.username,
                    config.oauth.client_id
                )
                .as_bytes(),
            );
            let baseline = rows.mail_cursor(&condition.condition_id).await?;
            let cursor = if let Some((account, generation, uid)) = baseline {
                anyhow::ensure!(account == digest, "mail account changed; review this wait");
                Some((u32::try_from(generation)?, u32::try_from(uid)?))
            } else {
                None
            };
            let observed = jeeves_connector::email::poll_inbox(&home, &config, cursor).await?;
            if cursor.is_none() {
                rows.establish_mail_cursor(
                    &condition.condition_id,
                    &digest,
                    observed.uid_validity,
                    observed.next_uid,
                )
                .await?;
                eprintln!(
                    "(jeeves) task {}: new-mail baseline established",
                    condition.task_id
                );
            }
            observed
                .unread_uid
                .map(|uid| json!({"mailbox":"INBOX","uidValidity":observed.uid_validity,"uid":uid}))
        }
        ConnectorWait::Calendar => {
            let config = config.calendar.context("calendar is not configured")?;
            let digest = jeeves_state::ledger::digest_of(
                format!(
                    "{}:{:?}:{}",
                    config.url,
                    config.oauth.as_ref().map(|app| &app.client_id),
                    config.timezone
                )
                .as_bytes(),
            );
            if let Some((account, _, _)) = rows.mail_cursor(&condition.condition_id).await? {
                anyhow::ensure!(
                    account == digest,
                    "calendar account changed; review this wait"
                );
            } else {
                rows.establish_mail_cursor(&condition.condition_id, &digest, 0, 0)
                    .await?;
            }
            let now = Utc::now();
            let events = jeeves_connector::calendar::read_events(
                &home,
                &config,
                now,
                now + Duration::minutes(15),
                &config.timezone,
            )
            .await?;
            calendar_candidate(&events, now)
        }
    };
    let Some(data) = data else {
        return Ok(false);
    };
    let event =
        jeeves_state::ledger::digest_of(format!("{}:{}", condition.condition_id, data).as_bytes());
    let lock = host.session_write_lock(&format!("task-control:{}", condition.task_id));
    let _guard = lock.lock().await;
    let task = host
        .tasks()
        .get(&condition.task_id)
        .await?
        .context("task is unavailable")?;
    if task.status != jeeves_state::TaskStatus::Suspended
        || task.suspend_reason.as_deref() != Some(jeeves_state::external_waits::INPUT_WAIT_REASON)
    {
        return Ok(false);
    }
    let fresh = rows
        .signal(
            &condition.condition_id,
            &condition.source,
            &condition.event_key,
            &event,
            &data.to_string(),
        )
        .await?;
    if fresh {
        eprintln!(
            "(jeeves) task {}: authorized connector input arrived",
            condition.task_id
        );
    }
    Ok(fresh)
}
