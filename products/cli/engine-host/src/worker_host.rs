//! The background task workers and wait pollers in `jeeves_runtime` run against this `Server`.
use crate::{EventSink, Server};
use jeeves_protocol::{ErrorObject, TurnStartParams};
use jeeves_runtime::{
    events::EventOutlet, task_workers::TaskWorkerHost, turn_host::BoxFuture, waits::Wake,
};
use jeeves_state::{CheckpointRow, dispatch::DispatchRow, external_waits::InputCondition};

impl TaskWorkerHost for Server {
    fn clone_worker_host(&self) -> Box<dyn TaskWorkerHost> {
        Box::new(self.clone())
    }

    fn task_workers(&self) -> i32 {
        self.settings().task_workers
    }

    fn has_model(&self) -> bool {
        self.resolved().is_some()
    }

    fn create_session<'a>(
        &'a self,
        session: &'a str,
        title: &'a str,
        cwd: Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.engine
                .chat
                .create_session(session, Some(title), cwd)
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn bind_task(&self, session: &str, owner: &str) -> Result<(), String> {
        self.host
            .permissions
            .bind_task(session, owner)
            .map_err(|error| error.to_string())
    }

    fn execute_task_turn<'a>(
        &'a self,
        params: TurnStartParams,
        sink: &'a dyn EventOutlet,
        row: &'a DispatchRow,
        owner: &'a str,
    ) -> BoxFuture<'a, Result<(), ErrorObject>> {
        Box::pin(async move {
            crate::turn::execute_turn(self, params, sink, crate::turn::Origin::Task(row, owner))
                .await
                .map(|_| ())
        })
    }

    fn schedule_resume(&self, sink: &dyn EventOutlet, row: CheckpointRow) {
        crate::resume::schedule_resume(self, sink, row);
    }

    fn resume_checkpoint(&self, row: CheckpointRow, waiting: Option<Wake>) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let (sink, _receiver) = EventSink::channel();
            crate::resume::resume_turn(self, &sink, row, waiting).await
        })
    }

    fn observe_input<'a>(
        &'a self,
        condition: &'a InputCondition,
    ) -> BoxFuture<'a, Option<anyhow::Result<Option<serde_json::Value>>>> {
        Box::pin(async move {
            let settings = self.settings();
            if !settings.permits_network() || !settings.has_capability("personal-ops") {
                return None;
            }
            let kind =
                jeeves_personal_ops::input_wait::kind(&condition.source, &condition.event_key)?;
            let rows = jeeves_state::external_waits::ExternalWaits::new(self.engine.pool.clone());
            Some(
                jeeves_personal_ops::input_wait::observe(&self.home(), &rows, condition, kind)
                    .await,
            )
        })
    }
}
