//! A human-selected native window belongs to one task and one live helper.
pub mod advice;
pub mod screen;
mod tools;
pub mod worker;
use anyhow::{Result, anyhow, bail, ensure};
use jeeves_protocol::*;
use std::sync::{Arc, Mutex};
pub use tools::DesktopTools;
use worker::Worker;
pub type Cmd = DesktopWorkerCommand;
pub type Reply = DesktopWorkerReply;

#[derive(Default)]
pub struct DesktopHost(pub Mutex<Option<Arc<Window>>>);
pub struct Window {
    pub task: String,
    pub owner: Option<String>,
    pub worker: Worker,
    pub lease: ControlLeaseRef,
    pub selected: std::sync::OnceLock<()>,
    pub state: tokio::sync::Mutex<WindowState>,
}
#[derive(Default)]
pub struct WindowState {
    pub observation: Option<DesktopObservation>,
    pub frame: Option<screen::Preview>,
}
impl DesktopHost {
    pub fn current(&self) -> Option<Arc<Window>> {
        self.0.lock().expect("window lock").clone()
    }
    pub fn window(&self, task: &str) -> Result<Arc<Window>> {
        self.current()
            .filter(|w| w.task == task && w.selected.get().is_some() && !w.worker.is_closing())
            .ok_or_else(|| anyhow!("Select a window for this task first"))
    }
    pub fn check(&self, w: &Arc<Window>) -> Result<()> {
        ensure!(
            !w.worker.is_closing() && self.current().is_some_and(|live| Arc::ptr_eq(&live, w)),
            "Window selection changed"
        );
        Ok(())
    }
    pub fn held_tasks(&self) -> Vec<String> {
        self.0
            .lock()
            .expect("window lock")
            .as_ref()
            .map(|window| window.task.clone())
            .into_iter()
            .collect()
    }

    pub fn stop_matching(&self, predicate: impl FnOnce(&Window) -> bool) -> Option<Arc<Window>> {
        let live = self.0.lock().expect("window lock");
        let window = live.as_ref().filter(|w| predicate(w))?;
        window.worker.close();
        Some(window.clone())
    }
    pub async fn finish_stop(&self, window: Option<Arc<Window>>) -> Result<()> {
        if let Some(window) = window {
            window.worker.wait().await?;
            let mut live = self.0.lock().expect("window lock");
            if live.as_ref().is_some_and(|w| Arc::ptr_eq(w, &window)) {
                live.take();
            }
        }
        Ok(())
    }
    pub async fn revoke(&self, task: Option<&str>, owner: Option<&str>) -> Result<()> {
        self.finish_stop(self.stop_matching(|w| {
            task.is_none_or(|t| t == w.task) && owner.is_none_or(|o| Some(o) == w.owner.as_deref())
        }))
        .await
    }
    pub async fn retire(&self, w: &Arc<Window>) -> Result<()> {
        self.finish_stop(self.stop_matching(|live| std::ptr::eq(live, w.as_ref())))
            .await
    }
    pub async fn exchange(&self, w: &Arc<Window>, cmd: Cmd) -> Result<Reply> {
        self.check(w)?;
        let result = w.worker.request(cmd).await;
        self.check(w)?;
        match result {
            Ok(Reply::Reselect { message }) => {
                self.retire(w).await?;
                Ok(Reply::Denied { message })
            }
            Ok(Reply::Unknown { message }) => {
                self.retire(w).await?;
                bail!("{message}")
            }
            Err(err) => {
                self.retire(w).await?;
                Err(err)
            }
            other => other,
        }
    }
}
pub fn check_lease(w: &Window, expected: Option<&ControlLeaseRef>) -> Result<()> {
    match expected {
        Some(lease) if lease.lease_id != w.lease.lease_id || lease.epoch != w.lease.epoch => {
            bail!("Desktop control changed; observe the window again")
        }
        _ => Ok(()),
    }
}

pub fn observed(reply: Reply, state: &mut WindowState) -> Result<DesktopObservation> {
    state.frame = None;
    match reply {
        Reply::Observed { observation } => {
            ensure!(
                !observation.observation_id.is_empty()
                    && observation.observation_id.len() <= 128
                    && observation.elements.len() <= 128,
                "Invalid desktop observation"
            );
            state.observation = Some(observation.clone());
            Ok(observation)
        }
        Reply::Denied { message } => bail!("{message}"),
        _ => bail!("Desktop helper omitted its observation"),
    }
}

/// One observation path for the RPC and the model tool. The caller owns task admission and
/// picks the window; this function owns the window's observation state.
pub async fn observe_window(desktop: &DesktopHost, w: &Arc<Window>) -> Result<DesktopObservation> {
    let mut state = w.state.lock().await;
    *state = WindowState::default();
    let mut observation = observed(desktop.exchange(w, Cmd::Observe).await?, &mut state)?;
    observation.lease = Some(w.lease.clone());
    Ok(observation)
}

/// One action path for the RPC and the model tool: validate against the fresh observation,
/// write the receipt before dispatch, resolve it after, and never replay an uncertain result.
/// The caller owns task admission and picks the window; this function owns the shared invariants.
pub async fn act_window(
    pool: &sqlx::SqlitePool,
    desktop: &DesktopHost,
    gate: &tokio::sync::Mutex<bool>,
    w: &Arc<Window>,
    p: DesktopActParams,
) -> Result<DesktopObservation> {
    check_lease(w, p.lease.as_ref())?;
    let mut state = w.state.lock().await;
    let observation = state
        .observation
        .as_ref()
        .filter(|o| o.observation_id == p.observation_id)
        .ok_or_else(|| anyhow!("Observe the window again"))?;
    ensure!(
        observation
            .elements
            .iter()
            .any(|e| e.id == p.element_id && e.actions.contains(&p.action)),
        "Action is outside the observed controls"
    );
    ensure!(
        match (p.action, &p.text) {
            (DesktopAction::SetText, Some(s)) =>
                s.len() <= 2048 && !s.chars().any(char::is_control),
            (DesktopAction::SetText, None) => false,
            (_, s) => s.is_none(),
        },
        "Expected plain text only for a text field"
    );
    *state = WindowState::default();
    jeeves_state::desktop::receipt_insert(
        pool,
        &p.observation_id,
        &p.task_id,
        &serde_json::to_string(&p.action)?,
    )
    .await?;
    let reply = desktop
        .exchange(
            w,
            Cmd::Act {
                observation_id: p.observation_id.clone(),
                element_id: p.element_id,
                action: p.action,
                text: p.text,
            },
        )
        .await?;
    let rejected = matches!(reply, Reply::Denied { .. });
    let mut result = observed(reply, &mut state);
    if let Ok(observation) = &mut result {
        observation.lease = Some(w.lease.clone());
    }
    if result.is_err() && !rejected {
        return result;
    }
    let status = if rejected { "rejected" } else { "confirmed" };
    let _gate = gate.lock().await;
    if !rejected {
        desktop.check(w)?;
    }
    jeeves_state::desktop::receipt_set_status(pool, &p.observation_id, status).await?;
    result
}
