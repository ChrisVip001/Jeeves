//! Host-side desktop RPC methods; the native window core lives in `jeeves_device_hosts::desktop`.
#[allow(hidden_glob_reexports)]
#[path = "desktop_rpc_screen.rs"]
mod screen;
use jeeves_device_hosts::desktop::worker::Worker;
use jeeves_device_hosts::desktop::*;

use crate::Server;
use anyhow::{Result, anyhow, ensure};
use jeeves_protocol::*;
use std::sync::Arc;

impl Server {
    async fn desktop_task(&self, task: &str) -> Result<jeeves_state::TaskRow> {
        self.engine
            .tasks
            .get(task)
            .await?
            .ok_or_else(|| anyhow!("Unknown task"))
    }
    async fn active_desktop_task(&self, task: &str) -> Result<jeeves_state::TaskRow> {
        let row = self.desktop_task(task).await?;
        ensure!(
            !row.status.is_terminal() && row.status != jeeves_state::TaskStatus::Suspended,
            "Task is paused or ended"
        );
        Ok(row)
    }
    pub async fn desktop_status(&self, p: TaskGetParams) -> Result<DesktopStatus> {
        self.desktop_task(&p.task_id).await?;
        let rows = jeeves_state::desktop::receipts(&self.engine.pool, &p.task_id).await?;
        let lease = self
            .host
            .browser
            .desktop
            .window(&p.task_id)
            .ok()
            .map(|w| w.lease.clone());
        let receipts = rows
            .into_iter()
            .map(|(id, status, a)| {
                Ok(DesktopReceipt {
                    id,
                    status,
                    action: serde_json::from_str(&a)?,
                    lease: lease.clone(),
                })
            })
            .collect::<Result<_>>()?;
        Ok(DesktopStatus {
            available: self
                .settings()
                .desktop_helper
                .is_some_and(|p| p.is_absolute() && p.is_file()),
            selected: lease.is_some(),
            screen_profile: self.screen_profile().await?,
            receipts,
            lease,
        })
    }
    pub async fn desktop_select(&self, p: TaskGetParams) -> Result<DesktopObservation> {
        let window = {
            let control = self.session_write_lock(&format!("task-control:{}", p.task_id));
            let _control = control.lock().await;
            let pending = self.host.browser.executor_gate.lock().await;
            self.host.browser.admitted_generation(*pending).await?;
            let task = self.active_desktop_task(&p.task_id).await?;
            let owner = task
                .session_id
                .as_deref()
                .map(|s| self.host.permissions.owner(s))
                .transpose()
                .map_err(anyhow::Error::msg)?;
            let helper = self
                .settings()
                .desktop_helper
                .ok_or_else(|| anyhow!("Desktop helper is not installed"))?;
            let mut live = self.host.browser.desktop.0.lock().expect("window lock");
            ensure!(
                live.is_none(),
                "Take over the selected window before selecting another"
            );
            let lease_id = jeeves_device_hosts::control_lease::desktop_lease_id(&p.task_id);
            let window = Arc::new(Window {
                task: p.task_id.clone(),
                owner: owner.clone(),
                worker: Worker::start(&helper)?,
                lease: ControlLeaseRef {
                    lease_id: lease_id.clone(),
                    epoch: 1,
                },
                selected: Default::default(),
                state: Default::default(),
            });
            *live = Some(window.clone());
            window
        };
        let mut state = window.state.lock().await;
        let result = self
            .host
            .browser
            .desktop
            .exchange(&window, Cmd::Select)
            .await
            .and_then(|r| observed(r, &mut state));
        match result {
            Ok(mut observation) => {
                window.selected.get_or_init(|| ());
                jeeves_device_hosts::control_lease::upsert(
                    &self.engine.pool,
                    &window.lease.lease_id,
                    &window.task,
                    window.owner.as_deref(),
                    "desktop",
                    window.lease.epoch,
                    "agent",
                    None,
                )
                .await?;
                observation.lease = Some(window.lease.clone());
                Ok(observation)
            }
            Err(error) => {
                jeeves_device_hosts::control_lease::revoke_task(
                    &self.engine.pool,
                    &window.task,
                    "selection failed",
                )
                .await?;
                self.host.browser.desktop.retire(&window).await?;
                Err(error)
            }
        }
    }
    pub async fn desktop_observe(&self, p: TaskGetParams) -> Result<DesktopObservation> {
        self.active_desktop_task(&p.task_id).await?;
        let w = self.host.browser.desktop.window(&p.task_id)?;
        observe_window(&self.host.browser.desktop, &w).await
    }
    pub async fn desktop_act(&self, p: DesktopActParams) -> Result<DesktopObservation> {
        let w = self.host.browser.desktop.window(&p.task_id)?;
        self.active_desktop_task(&p.task_id).await?;
        act_window(
            &self.engine.pool,
            &self.host.browser.desktop,
            &self.host.browser.executor_gate,
            &w,
            p,
        )
        .await
    }
    pub async fn desktop_takeover(&self, p: TaskGetParams) -> Result<DesktopStatus> {
        let _gate = self.host.browser.executor_gate.lock().await;
        jeeves_device_hosts::control_lease::revoke_task(
            &self.engine.pool,
            &p.task_id,
            "human takeover",
        )
        .await?;
        self.host
            .browser
            .desktop
            .revoke(Some(&p.task_id), None)
            .await?;
        self.desktop_status(p).await
    }
}
