//! Profiles constrain and select registered components. They cannot grant tool access.
use anyhow::{Result, ensure};
use jeeves_kernel::{
    domain::StrategyKind,
    strategy::{CapabilityPackSpec, ExecutionStrategy, RunBinding, VerifierContract},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Profile {
    pub id: String,
    pub version: String,
    pub strategy: StrategyKind,
    pub packs: BTreeMap<String, String>,
    pub tools: BTreeSet<String>,
    pub max_steps: u32,
}

impl Profile {
    pub fn bind(
        &self,
        owner: &str,
        strategy: &dyn ExecutionStrategy,
        packs: &[CapabilityPackSpec],
        grants: &BTreeSet<String>,
        verifier: &dyn VerifierContract,
    ) -> Result<RunBinding> {
        ensure!(
            self.strategy == strategy.kind(),
            "Strategy not allowed by profile"
        );
        ensure!(
            self.packs.len() == packs.len(),
            "Capabilities do not match profile"
        );
        let mut resolved = packs.to_vec();
        resolved.sort_by(|a, b| a.id.cmp(&b.id));
        let mut declared_tools = BTreeSet::new();
        for ((id, version), pack) in self.packs.iter().zip(&resolved) {
            ensure!(
                pack.id == *id && pack.version == *version && !pack.digest.is_empty(),
                "Unpinned capability"
            );
            declared_tools.extend(pack.allowed_tools.iter().cloned());
        }
        if resolved.is_empty() {
            declared_tools.clone_from(&self.tools);
        }
        Ok(RunBinding {
            owner: owner.into(),
            profile_id: self.id.clone(),
            profile_version: self.version.clone(),
            strategy: self.strategy,
            strategy_revision: strategy.revision(),
            packs: resolved,
            allowed_tools: self
                .tools
                .intersection(grants)
                .filter(|tool| declared_tools.contains(*tool))
                .cloned()
                .collect(),
            verifier_revision: verifier.revision().into(),
            max_steps: self.max_steps,
        })
    }
}
