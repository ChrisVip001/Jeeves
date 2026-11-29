//! Measured launch identity for evidence tools. Persist only digests of transport configuration.
use crate::mcp::config::{ServerSpec, Transport};
use jeeves_state::workspace::FileMeasurement;
use std::path::Path;

pub(crate) struct Release {
    pub artifact: FileMeasurement,
    launcher: Option<FileMeasurement>,
}

impl Release {
    pub fn measure(spec: &ServerSpec) -> Result<Option<Self>, String> {
        let Some(entry) = &spec.evidence_entrypoint else {
            if !spec.evidence_releases.is_empty() {
                return Err("trusted upgrades require an evidence_entrypoint".into());
            }
            return Ok(None);
        };
        let command = Path::new(spec.command.as_deref().unwrap_or_default());
        if !entry.is_absolute() || !command.is_absolute() {
            return Err("evidence entrypoint and command must be absolute local paths".into());
        }
        let launcher = if entry == command {
            None
        } else {
            if spec
                .args
                .as_ref()
                .and_then(|args| args.first())
                .map(Path::new)
                != Some(entry.as_path())
            {
                return Err(
                    "evidence entrypoint must be the command or its first script argument".into(),
                );
            }
            Some(FileMeasurement::read(command).map_err(|e| e.to_string())?)
        };
        let artifact = FileMeasurement::read(entry).map_err(|e| e.to_string())?;
        Ok(Some(Self { artifact, launcher }))
    }

    pub fn check(&self) -> Result<(), String> {
        for saved in std::iter::once(&self.artifact).chain(self.launcher.iter()) {
            if &FileMeasurement::read(Path::new(&saved.path)).map_err(|e| e.to_string())? != saved {
                return Err("Connector release changed during handshake".into());
            }
        }
        Ok(())
    }
}

pub(crate) fn route(spec: &ServerSpec, transport: &Transport, release: Option<&Release>) -> String {
    let bearer = match transport {
        Transport::Http { token, .. } => token.clone(),
        Transport::OAuth { .. } | Transport::Stdio { .. } => None,
    };
    let bytes = serde_json::to_vec(&(
        &spec.name,
        &spec.command,
        &spec.args,
        &spec.url,
        &spec.auth_env,
        &spec.oauth,
        &spec.env,
        &spec.evidence_entrypoint,
        release.and_then(|r| r.launcher.as_ref()).map(|l| &l.sha256),
        bearer,
    ))
    .expect("serializable connector route");
    jeeves_state::ledger::digest_of(&bytes)
}
