//! Profiles constrain and select registered components. They cannot grant tool access.
use anyhow::{Result, ensure};
use jeeves_kernel::{
    domain::StrategyKind,
    strategy::{CapabilityPackSpec, ModeIdentity, RunBinding, VerifierContract},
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
        strategy: &dyn ModeIdentity,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileFile {
    agent: Agent,
    execution: Execution,
    capabilities: Selection,
    verification: Verification,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Agent {
    id: String,
    version: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Execution {
    #[serde(default)]
    effects: BTreeMap<String, String>,
    mode: String,
    #[serde(default)]
    allowed_modes: BTreeSet<String>,
    max_steps: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    list: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Verification {
    verifiers: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    id: String,
    version: String,
    provides: Provides,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Provides {
    #[serde(default)]
    workflows: BTreeSet<String>,
    tools: BTreeSet<String>,
    verifiers: BTreeSet<String>,
}

#[derive(Default)]
pub struct CapabilityRegistry<'a> {
    packs: BTreeMap<String, CapabilityPackSpec>,
    verifiers: BTreeMap<String, (String, &'a dyn VerifierContract)>,
}

impl<'a> CapabilityRegistry<'a> {
    pub fn register(
        &mut self,
        source: &str,
        pack: CapabilityPackSpec,
        verifiers: &[(&str, &'a dyn VerifierContract)],
    ) -> Result<()> {
        let manifest: Manifest = toml::from_str(source)?;
        ensure!(
            manifest.id == pack.id && manifest.version == pack.version && !pack.digest.is_empty(),
            "Capability identity mismatch"
        );
        ensure!(
            manifest.provides.tools == pack.allowed_tools.iter().cloned().collect(),
            "Registered tools differ from manifest"
        );
        for path in &manifest.provides.workflows {
            ensure!(
                path.starts_with("workflows/")
                    && std::path::Path::new(path)
                        .components()
                        .all(|part| matches!(part, std::path::Component::Normal(_))),
                "Invalid declared workflow path"
            );
        }
        let ids: BTreeSet<_> = verifiers.iter().map(|(id, _)| id.to_string()).collect();
        ensure!(
            ids.len() == verifiers.len() && ids == manifest.provides.verifiers,
            "Registered verifiers differ from manifest"
        );
        ensure!(
            !self.packs.contains_key(&manifest.id)
                && ids.iter().all(|id| !self.verifiers.contains_key(id)),
            "Duplicate capability or verifier"
        );
        self.packs.insert(manifest.id.clone(), pack);
        self.verifiers.extend(
            verifiers
                .iter()
                .map(|(id, v)| (id.to_string(), (manifest.id.clone(), *v))),
        );
        Ok(())
    }
}

impl ProfileFile {
    pub fn parse(source: &str) -> Result<Self> {
        let profile: Self = toml::from_str(source)?;
        ensure!(
            !profile.agent.id.is_empty()
                && !profile.agent.version.is_empty()
                && profile.execution.max_steps > 0,
            "Invalid agent profile"
        );
        for mode in std::iter::once(&profile.execution.mode).chain(&profile.execution.allowed_modes)
        {
            ensure!(
                matches!(mode.as_str(), "autonomous" | "workflow" | "hybrid"),
                "Unknown execution mode {mode}"
            );
        }
        ensure!(
            profile
                .capabilities
                .list
                .iter()
                .collect::<BTreeSet<_>>()
                .len()
                == profile.capabilities.list.len(),
            "Duplicate capability"
        );
        Ok(profile)
    }

    pub fn default_mode(&self) -> &str {
        &self.execution.mode
    }

    pub fn bind<'a>(
        &self,
        owner: &str,
        mode: &dyn ModeIdentity,
        mode_id: &str,
        registry: &CapabilityRegistry<'a>,
        grants: &BTreeSet<String>,
    ) -> Result<(RunBinding, &'a dyn VerifierContract)> {
        use anyhow::Context;
        ensure!(self.permits(mode_id), "Mode outside profile");
        let [id] = self.verification.verifiers.as_slice() else {
            anyhow::bail!("Expected one aggregate verifier")
        };
        let (capability, verifier) = registry
            .verifiers
            .get(id)
            .with_context(|| format!("Unknown verifier {id}"))?;
        ensure!(
            self.capabilities.list.contains(capability),
            "Verifier belongs to a capability outside the profile"
        );
        let verifier = *verifier;
        ensure!(
            matches!(
                (mode_id, mode.kind()),
                ("autonomous", StrategyKind::ReAct)
                    | ("workflow", StrategyKind::Workflow)
                    | ("hybrid", StrategyKind::Hybrid)
            ),
            "Mode identity differs from registered implementation"
        );
        let packs = self
            .capabilities
            .list
            .iter()
            .map(|id| {
                registry
                    .packs
                    .get(id)
                    .cloned()
                    .with_context(|| format!("Unknown capability {id}"))
            })
            .collect::<Result<Vec<_>>>()?;
        let profile = Profile {
            id: self.agent.id.clone(),
            version: self.agent.version.clone(),
            strategy: mode.kind(),
            packs: packs
                .iter()
                .map(|p| (p.id.clone(), p.version.clone()))
                .collect(),
            tools: packs
                .iter()
                .flat_map(|p| p.allowed_tools.iter().cloned())
                .collect(),
            max_steps: self.execution.max_steps,
        };
        Ok((
            profile.bind(owner, mode, &packs, grants, verifier)?,
            verifier,
        ))
    }
}

impl ProfileFile {
    pub fn effect_workflow<'a>(
        &'a self,
        effect: &str,
        capability: &str,
        manifest: &str,
    ) -> Result<&'a str> {
        use anyhow::Context;
        let pack: Manifest = toml::from_str(manifest)?;
        ensure!(
            self.permits("hybrid")
                && pack.id == capability
                && self.capabilities.list.contains(&pack.id),
            "Profile does not admit this hybrid capability"
        );
        let path = self
            .execution
            .effects
            .get(effect)
            .with_context(|| format!("No workflow selected for {effect}"))?;
        ensure!(
            pack.provides.workflows.contains(path),
            "Workflow outside the capability manifest"
        );
        Ok(path)
    }
    pub fn permits(&self, mode: &str) -> bool {
        self.execution.mode == mode || self.execution.allowed_modes.contains(mode)
    }
    pub fn selects(&self, capability: &str, verifier: &str) -> bool {
        self.capabilities.list.iter().any(|id| id == capability)
            && self.verification.verifiers.iter().any(|id| id == verifier)
    }
}
