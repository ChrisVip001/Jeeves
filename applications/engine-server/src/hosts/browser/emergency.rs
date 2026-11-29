//! One operator latch per Runtime. Releasing it never reopens a task or replays input.
use super::{BrowserHost, Session};
use anyhow::{Result, anyhow, ensure};
use jeeves_protocol::ExecutorControlView;
use std::sync::Arc;

impl BrowserHost {
    pub(crate) async fn executor_status(&self) -> Result<ExecutorControlView> {
        let pending = self.executor_gate.lock().await;
        ensure!(
            !*pending,
            "Emergency stop did not complete; retry stop before releasing"
        );
        self.read_control().await
    }

    async fn read_control(&self) -> Result<ExecutorControlView> {
        let (stopped, generation) = jeeves_state::executor::control(&self.pool).await?;
        Ok(ExecutorControlView {
            stopped,
            generation,
        })
    }

    pub(crate) async fn admitted_generation(&self, stop_pending: bool) -> Result<i32> {
        let state = self.read_control().await?;
        ensure!(
            !stop_pending && !state.stopped,
            "Executors are stopped; a human must release the emergency stop first"
        );
        Ok(state.generation)
    }

    pub(super) async fn register(&self, session: Arc<Session>, generation: i32) -> Result<()> {
        let pending = self.executor_gate.lock().await;
        ensure!(
            self.admitted_generation(*pending).await? == generation,
            "Executor control changed while opening the browser"
        );
        self.sessions
            .lock()
            .map_err(|_| anyhow!("Browser sessions unavailable"))?
            .insert(session.task.clone(), session);
        Ok(())
    }

    pub(crate) async fn emergency_stop(&self) -> Result<ExecutorControlView> {
        let mut pending = self.executor_gate.lock().await;
        *pending = true;
        let mut workers = Vec::new();
        for session in self
            .sessions
            .lock()
            .map_err(|_| anyhow!("Browser sessions unavailable"))?
            .values()
        {
            session.worker.close();
            workers.push(session.worker.clone());
        }
        let desktop_tasks = self.desktop.held_tasks();
        let desktop = self.desktop.stop_matching(|_| true);
        jeeves_state::executor::stop_all(&self.pool).await?;
        let held = jeeves_state::executor::held_tasks(&self.pool).await?;
        for task in held.into_iter().chain(desktop_tasks) {
            crate::control_lease::revoke_task(&self.pool, &task, "emergency stop").await?;
        }
        self.desktop.finish_stop(desktop).await?;
        for worker in workers {
            worker.wait_closed().await?;
        }
        self.sessions
            .lock()
            .map_err(|_| anyhow!("Browser sessions unavailable"))?
            .clear();
        *pending = false;
        self.read_control().await
    }

    pub(crate) async fn release(&self, expected: i32) -> Result<ExecutorControlView> {
        let pending = self.executor_gate.lock().await;
        ensure!(
            !*pending,
            "Emergency stop did not complete; retry stop before releasing"
        );
        let changed = jeeves_state::executor::release(&self.pool, expected).await?;
        ensure!(
            changed,
            "Stop generation changed; inspect the current state before releasing"
        );
        self.read_control().await
    }
}
