use jeeves_protocol::{ErrorObject, ServerNotification, TaskUpdatedNotification, codes};
use jeeves_state::{Artifacts, TaskRow, TaskStatus, Tasks, completions::Completions};
use sqlx::sqlite::SqlitePool;
use std::{path::PathBuf, sync::Arc};
use tokio::sync::Mutex as AsyncMutex;

use crate::events::EventSink;

pub trait TaskHost {
    fn pool(&self) -> &SqlitePool;
    fn tasks(&self) -> &Tasks;
    fn artifacts(&self) -> &Artifacts;
    fn completions(&self) -> &Completions;
    fn home(&self) -> PathBuf;
    fn session_write_lock(&self, session_id: &str) -> Arc<AsyncMutex<()>>;
    fn has_active_turn(&self, session_id: &str) -> bool;
}

pub fn invalid(error: impl std::fmt::Display) -> ErrorObject {
    ErrorObject {
        code: codes::INVALID_PARAMS,
        message: error.to_string(),
        data: None,
    }
}

pub fn internal(error: impl std::fmt::Display) -> ErrorObject {
    ErrorObject {
        code: codes::INTERNAL_ERROR,
        message: error.to_string(),
        data: None,
    }
}

pub fn narrow(value: i64) -> i32 {
    value.clamp(0, i32::MAX as i64) as i32
}

pub fn notify(sink: &EventSink, row: &TaskRow, reason: Option<&str>) {
    sink.notification(ServerNotification::TaskUpdated(TaskUpdatedNotification {
        task_id: row.id.clone(),
        session_id: row.session_id.clone(),
        status: row.status.as_str().to_string(),
        rounds_used: row.rounds_used,
        reason: reason.map(str::to_string),
    }));
}

pub fn is_stopped(row: &TaskRow) -> bool {
    row.status != TaskStatus::Done && row.current_turn_id.is_none()
}
