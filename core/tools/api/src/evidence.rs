//! Identity of a read implementation presented by the installed tool registry.
use crate::ToolRegistry;
use anyhow::{Result, ensure};
use jeeves_protocol::EvidenceReads;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Origin {
    pub contract: String,
    pub version: String,
    pub artifact: Option<String>,
    pub compatible: BTreeMap<String, String>,
}

pub type Bindings = BTreeMap<String, Origin>;

impl ToolRegistry {
    pub fn bind_connector(&mut self, name: String, origin: Origin) {
        self.evidence_origins.insert(name, origin);
    }

    pub fn is_connector(&self, name: &str) -> bool {
        self.evidence_origins.contains_key(name)
    }

    pub fn evidence_bindings(&self, reads: &EvidenceReads) -> Result<Bindings> {
        let mut bindings = Bindings::new();
        for (name, arguments) in reads {
            let tool = self
                .get(name)
                .ok_or_else(|| anyhow::anyhow!("Evidence source {name} is unavailable"))?;
            let origin = self.evidence_origins.get(name);
            let version = origin.map_or("builtin", |o| &o.version);
            ensure!(
                !version.trim().is_empty(),
                "Evidence source {name} has no verifiable connector identity"
            );
            let data = serde_json::to_vec(&(
                name,
                arguments,
                origin.map(|o| &o.contract),
                &tool.description,
                &tool.input_schema,
                self.effect(name),
            ))?;
            bindings.insert(
                name.clone(),
                Origin {
                    contract: jeeves_state::ledger::digest_of(&data),
                    version: version.to_owned(),
                    artifact: origin.and_then(|o| o.artifact.clone()),
                    compatible: origin.map(|o| o.compatible.clone()).unwrap_or_default(),
                },
            );
        }
        Ok(bindings)
    }
}

pub fn verify(original: &Bindings, current: &Bindings) -> Result<()> {
    ensure!(
        original.len() == current.len(),
        "Evidence grant set changed"
    );
    for (name, old) in original {
        let now = current
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("Evidence source {name} is unavailable"))?;
        ensure!(
            old.contract == now.contract
                && (if old.version == now.version {
                    old.artifact == now.artifact
                } else {
                    now.artifact.as_ref().is_some_and(|sha| {
                        old.compatible.get(&now.version) == Some(sha)
                            && now.compatible.get(&now.version) == Some(sha)
                    })
                }),
            "Cannot verify original evidence grant for {name}: connector contract or trusted release changed"
        );
    }
    Ok(())
}
