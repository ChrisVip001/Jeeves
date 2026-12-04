use crate::events::EventOutlet;
use jeeves_protocol::{ErrorObject, ServerNotification, TaskUpdatedNotification, codes};
use jeeves_state::{
    Artifacts, Checkpoints, Events, Runs, Steps, TaskRow, TaskStatus, Tasks, Usage,
    completions::Completions,
};
use jeeves_verification::verify::CommandRunner;
use serde_json::Value;
use sqlx::sqlite::SqlitePool;
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
};
use tokio::sync::Mutex as AsyncMutex;

use crate::turn_host::{BoxFuture, TurnHost};
use jeeves_protocol::{InteractionSource, TaskInputView};
use jeeves_state::dispatch::DispatchRow;

pub trait TaskHost {
    fn pool(&self) -> &SqlitePool;
    fn tasks(&self) -> &Tasks;
    fn artifacts(&self) -> &Artifacts;
    fn completions(&self) -> &Completions;
    fn checkpoints(&self) -> &Checkpoints;
    fn runs(&self) -> &Runs;
    fn usage(&self) -> &Usage;
    fn steps(&self) -> Steps {
        Steps::new(self.pool().clone())
    }
    fn events(&self) -> Events {
        Events::new(self.pool().clone())
    }
    fn home(&self) -> PathBuf;
    fn session_write_lock(&self, session_id: &str) -> Arc<AsyncMutex<()>>;
    fn active_turn_ids(&self, _session_id: &str) -> Vec<String> {
        Vec::new()
    }
    fn has_active_turn(&self, session_id: &str) -> bool {
        !self.active_turn_ids(session_id).is_empty()
    }

    fn plan_snapshot<'a>(
        &'a self,
        _task_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Value>, String>> + Send + 'a>> {
        Box::pin(async { Ok(None) })
    }

    fn verification_runner(
        &self,
        _session_id: &str,
        _turn_id: &str,
        _sink: &dyn EventOutlet,
        _turn_cwd: Option<&Path>,
        _task: Option<&TaskRow>,
    ) -> Option<Arc<dyn CommandRunner>> {
        None
    }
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

pub fn notify(sink: &dyn EventOutlet, row: &TaskRow, reason: Option<&str>) {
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

/// Host capabilities needed by the generic task service facade.
pub trait TaskServiceHost: TurnHost + Clone {
    fn task_source<'a>(&'a self, task_id: &'a str) -> BoxFuture<'a, Option<InteractionSource>>;
    fn task_dispatch<'a>(&'a self, task_id: &'a str) -> BoxFuture<'a, Option<DispatchRow>>;
    fn task_external_wait_view<'a>(
        &'a self,
        task_id: &'a str,
    ) -> BoxFuture<'a, Option<TaskInputView>>;
    fn task_unresolved_dependencies<'a>(
        &'a self,
        task_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, String>>;

    fn completion_approval_decisions(
        &self,
        rows: Option<Vec<jeeves_state::completions::ReceiptApproval>>,
    ) -> Option<Vec<jeeves_protocol::ReceiptApproval>>;
}
