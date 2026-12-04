//! Thin host adapter for MCP-owned connector settings.

pub use jeeves_mcp::connector_settings::register_native;
pub fn apply(
    home: &std::path::Path,
    base: &jeeves_tools::ToolRegistry,
) -> jeeves_tools::ToolRegistry {
    jeeves_mcp::connector_settings::apply(home, base, effect_plan)
}

pub(crate) fn effect_plan(
    step: jeeves_connector::reviewed::EffectStep<'_>,
) -> jeeves_connector::reviewed::EffectProgress<'_> {
    use jeeves_kernel::strategy::{ModeIdentity, StrategyInput};
    use jeeves_runtime::mode::{Advance, RunContext};
    Box::pin(async move {
        let profile_data = include_str!("../../../../profiles/jeeves.toml");
        let profile = jeeves_config::profile::ProfileFile::parse(profile_data)?;
        anyhow::ensure!(
            profile.permits("hybrid") && profile.selects("personal-ops", "receiver-readback"),
            "Profile does not authorize receiver verification"
        );
        let mode = jeeves_exec_hybrid::Hybrid::load(
            jeeves_personal_ops::workflow(profile.effect_workflow(
                step.effect,
                "personal-ops",
                jeeves_personal_ops::MANIFEST,
            )?)?,
            &jeeves_kernel::workflow::digest(&[profile_data, jeeves_personal_ops::MANIFEST]),
            std::collections::BTreeMap::from([("envelope".into(), step.envelope.clone())]),
            Box::new(jeeves_exec_workflow::Actions),
        )?;
        let input = StrategyInput {
            task_id: step.id.into(),
            run_id: step.id.into(),
            goal: "Submit the reviewed envelope".into(),
            step_seq: step.checkpoint.map_or(1, |c| c.step_seq),
            checkpoint: step.checkpoint.cloned(),
            available_packs: vec!["personal-ops".into()],
            approved_operation: step.approved,
            external_input: None,
            verification: None,
            observations: vec![],
        };
        let Advance::Decision(decision) = jeeves_runtime::runtime_engine::RuntimeEngine::advance(
            &mode,
            &mut RunContext::Checkpoint(&input),
        )
        .await?
        else {
            anyhow::bail!("Expected external action workflow decision")
        };
        Ok((mode.revision(), *decision))
    })
}

pub fn connector_settings(
    host: &crate::server::HostConfig,
) -> Result<jeeves_protocol::ConnectorSettingsResponse, String> {
    jeeves_mcp::connector_settings::settings(&host.home())
}

pub async fn save_connector_settings(
    sessions: &crate::server::SessionControls,
    host: &crate::server::HostConfig,
    params: jeeves_protocol::ConnectorSettingsSaveParams,
) -> Result<jeeves_protocol::ConnectorSettingsResponse, String> {
    let lock = sessions.session_write_lock("connector-settings");
    let _guard = lock.lock().await;
    let result = jeeves_mcp::connector_settings::save(&host.home(), params)?;
    host.capabilities.invalidate();
    eprintln!("(jeeves) connector settings saved; effective in the next turn");
    Ok(result)
}
