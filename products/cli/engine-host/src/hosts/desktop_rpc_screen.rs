//! Host-side window screen preview RPCs.
use super::*;
use crate::Server;
use crate::hosts::desktop::screen::Preview;
use anyhow::{Result, anyhow, bail, ensure};
use jeeves_config::models::{self, ModelProfile};
use jeeves_model::{Resolved, Wire};

impl Server {
    pub(super) async fn screen_profile(&self) -> Result<Option<String>> {
        jeeves_state::desktop::model_profile(&self.engine.pool).await
    }
    fn screen_settings(&self, id: &str) -> Result<ModelProfile> {
        models::find(&self.host.models.read().expect("models lock"), id)
            .cloned()
            .ok_or_else(|| anyhow!("Screen profile no longer exists"))
    }
    fn screen_destination(&self, profile: &ModelProfile) -> Result<(Resolved, String)> {
        let mut settings = self.settings();
        let home = settings.home.clone();
        models::apply_profile(
            profile,
            &home,
            &mut *self.host.secrets.lock().expect("secrets lock"),
            &mut settings,
        );
        let resolved = jeeves_model::resolve_screen(&settings, &self.host.catalog)
            .map_err(anyhow::Error::msg)?;
        ensure!(resolved.vision, "Select a vision-capable screen profile");
        let info = self
            .host
            .catalog
            .lookup(&resolved.provider_id)
            .ok_or_else(|| anyhow!("Unknown screen provider"))?;
        let url = reqwest::Url::parse(
            settings
                .base_url
                .as_deref()
                .or(info.base_url.as_deref())
                .unwrap_or(match info.wire {
                    Wire::Anthropic => "https://api.anthropic.com",
                    _ => "https://api.openai.com",
                }),
        )?;
        let destination = format!(
            "{} · {} · {}",
            profile.id,
            resolved.model,
            url.origin().ascii_serialization()
        );
        Ok((resolved, destination))
    }
    pub async fn desktop_model(&self, p: DesktopModelParams) -> Result<DesktopStatus> {
        self.desktop_task(&p.task_id).await?;
        if let Some(id) = &p.profile_id {
            self.screen_destination(&self.screen_settings(id)?)?;
        }
        let w = self.host.browser.desktop.current();
        let mut state = match w.as_ref() {
            Some(w) => Some(w.state.lock().await),
            None => None,
        };
        jeeves_state::desktop::set_model_profile(&self.engine.pool, p.profile_id.as_deref())
            .await?;
        if let Some(s) = state.as_mut() {
            s.frame = None;
        }
        self.desktop_status(TaskGetParams { task_id: p.task_id })
            .await
    }
    pub async fn desktop_frame(&self, p: DesktopFrameParams) -> Result<DesktopFrame> {
        self.active_desktop_task(&p.task_id).await?;
        let w = self.host.browser.desktop.window(&p.task_id)?;
        check_lease(&w, p.lease.as_ref())?;
        let mut state = w.state.lock().await;
        state.frame = None;
        ensure!(
            state
                .observation
                .as_ref()
                .is_some_and(|o| o.observation_id == p.observation_id),
            "Observe the selected window before capturing it"
        );
        let share = if p.local_only.unwrap_or_default() {
            None
        } else {
            let id = self
                .screen_profile()
                .await?
                .ok_or_else(|| anyhow!("Choose a screen model before previewing"))?;
            let profile = self.screen_settings(&id)?;
            let (resolved, destination) = self.screen_destination(&profile)?;
            Some((serde_json::to_string(&profile)?, resolved, destination))
        };
        let frame_id = jeeves_state::desktop::new_frame_id(&self.engine.pool).await?;
        let jpeg = match self
            .host
            .browser
            .desktop
            .exchange(
                &w,
                Cmd::Frame {
                    observation_id: p.observation_id,
                },
            )
            .await?
        {
            Reply::Frame { jpeg } => jpeg,
            Reply::Denied { message } => bail!("{message}"),
            _ => bail!("Desktop helper omitted its frame"),
        };
        Preview::check(&jpeg)?;
        let data_url = format!("data:image/jpeg;base64,{jpeg}");
        let destination = share.map(|(profile, resolved, destination)| {
            state.frame = Some(Preview {
                id: frame_id.clone(),
                profile,
                resolved,
                jpeg,
            });
            destination
        });
        Ok(DesktopFrame {
            frame_id,
            data_url,
            destination,
        })
    }
    pub async fn desktop_share(&self, p: DesktopShareParams) -> Result<DesktopAdvice> {
        ensure!(
            p.confirmed,
            "Confirm sharing the preview with its displayed destination"
        );
        let task = self.active_desktop_task(&p.task_id).await?;
        let w = self.host.browser.desktop.window(&p.task_id)?;
        check_lease(&w, p.lease.as_ref())?;
        let mut state = w.state.lock().await;
        ensure!(
            state.frame.as_ref().is_some_and(|f| f.id == p.frame_id),
            "Window preview expired"
        );
        let frame = state.frame.take().expect("checked frame");
        let id = self
            .screen_profile()
            .await?
            .ok_or_else(|| anyhow!("Screen model cleared"))?;
        ensure!(
            serde_json::to_string(&self.screen_settings(&id)?)? == frame.profile,
            "Screen destination changed; preview again"
        );
        let reply = self.host.browser.desktop.exchange(&w, Cmd::Observe).await?;
        observed(reply, &mut state)?;
        let observation = state.observation.clone();
        drop(state);
        let mut stopped = w.worker.cancellation();
        self.host.browser.desktop.check(&w)?;
        let run = match &task.current_turn_id {
            Some(turn) => self.engine.runs.for_turn(turn).await?,
            None => None,
        };
        let model = crate::turn::meter::for_owner(
            &self.engine.pool,
            &frame.resolved,
            task.session_id.as_deref().unwrap_or(&task.id),
            &frame.id,
            Some(&task.id),
            run.as_ref().map(|r| r.id.as_str()),
            "screen",
        );
        jeeves_computer_use::desktop::advice::advise(
            &frame,
            observation.as_ref(),
            model.client.as_ref(),
            &mut stopped,
        )
        .await
    }
}
