//! Human-only input declarations and signals; events cannot create tasks or grant permissions.
use crate::events::EventOutlet;
use crate::task_host::{TaskHost, notify};
use jeeves_protocol::{
    AgentTaskView, ErrorObject, TaskEnvelope, TaskInputView, TaskSignalParams, TaskSignalResponse,
    TaskWaitParams, codes,
};
use jeeves_state::{
    TaskRow,
    external_waits::{ExternalWaits, InputCondition, NewInputCondition},
};
use std::{future::Future, pin::Pin};

pub trait TaskInputHost: TaskHost {
    fn is_supported_connector_wait(&self, source: &str, event_key: &str) -> bool;
    fn task_view<'a>(
        &'a self,
        row: &'a TaskRow,
    ) -> Pin<Box<dyn Future<Output = Result<AgentTaskView, ErrorObject>> + Send + 'a>>;
}

fn invalid(error: impl std::fmt::Display) -> ErrorObject {
    ErrorObject {
        code: codes::INVALID_PARAMS,
        message: format!("Task input rejected: {error}"),
        data: None,
    }
}

pub fn view(input: InputCondition) -> TaskInputView {
    TaskInputView {
        condition_id: input.condition_id,
        source: input.source,
        event_key: input.event_key,
        description: input.description,
        state: if input.consumed_run_id.is_some() {
            "consumed"
        } else if input.event_id.is_some() {
            "received"
        } else {
            "pending"
        }
        .into(),
        expires_at: input.expires_at,
        event_id: input.event_id,
        received_at: input.received_at,
        data: input
            .payload_json
            .and_then(|body| serde_json::from_str(&body).ok()),
    }
}
pub async fn declare<H: TaskInputHost>(
    host: &H,
    sink: &dyn EventOutlet,
    params: TaskWaitParams,
) -> Result<TaskEnvelope, ErrorObject> {
    if params.source.trim().starts_with("connector:")
        && !host.is_supported_connector_wait(params.source.trim(), params.event_key.trim())
    {
        return Err(invalid(
            "supported connector waits: connector:email/new-unread and connector:calendar/upcoming-15m",
        ));
    }
    let lock = host.session_write_lock(&format!("task-control:{}", params.task_id));
    let _guard = lock.lock().await;
    let expires = params
        .expires_at
        .as_deref()
        .map(|text| {
            chrono::DateTime::parse_from_rfc3339(text)
                .map(|time| time.with_timezone(&chrono::Utc).to_rfc3339())
                .map_err(invalid)
        })
        .transpose()?;
    let id = format!("{}:input", params.task_id);
    ExternalWaits::new(host.pool().clone())
        .define(NewInputCondition {
            condition_id: &id,
            task_id: &params.task_id,
            source: params.source.trim(),
            event_key: params.event_key.trim(),
            description: params.description.trim(),
            expires_at: expires.as_deref(),
        })
        .await
        .map_err(invalid)?;
    let task = host
        .tasks()
        .get(&params.task_id)
        .await
        .map_err(invalid)?
        .ok_or_else(|| invalid("Task is unavailable"))?;
    notify(sink, &task, Some("External input condition declared"));
    Ok(TaskEnvelope {
        task: host.task_view(&task).await?,
    })
}
pub async fn signal<H: TaskHost>(
    host: &H,
    params: TaskSignalParams,
) -> Result<TaskSignalResponse, ErrorObject> {
    let (task_id, fresh) = crate::input::signal(
        host.pool(),
        &params.condition_id,
        &params.source,
        &params.event_key,
        &params.event_id,
        &params.data,
    )
    .await
    .map_err(invalid)?;
    Ok(TaskSignalResponse {
        task_id,
        accepted: true,
        duplicate: !fresh,
    })
}

/// An inbound channel message. If a task is waiting for exactly this source and event key, the
/// message becomes that task's input (once per `source_key`); otherwise nothing happens and the
/// caller handles it as an ordinary message.
pub async fn wake<H: TaskHost>(
    host: &H,
    params: jeeves_protocol::TaskWakeParams,
) -> Result<jeeves_protocol::TaskWakeResponse, ErrorObject> {
    use jeeves_protocol::TaskWakeResponse;
    let result = crate::input::route(
        host.pool(),
        &params.source,
        &params.event_key,
        &params.source_key,
        &params.data,
    )
    .await
    .map_err(invalid)?;
    let (task_id, fresh) = result.unzip();
    Ok(TaskWakeResponse {
        woken: fresh == Some(true),
        duplicate: fresh == Some(false),
        task_id,
    })
}
