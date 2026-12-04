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
    #[serde(default)]
    pub runtime: crate::runtime_defaults::RuntimeDefaults,
    agent: Agent,
    execution: Execution,
    capabilities: Selection,
    verification: Verification,
    pub security: SecuritySelection,
    pub memory: MemorySelection,
    pub models: ModelTiers,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Agent {
    name: String,
    persona: String,
    id: String,
    version: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Execution {
    planner: Planner,
    recovery: bool,
    checkpoint: bool,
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
    discovery: Option<String>,
    #[serde(default)]
    list: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Verification {
    verifiers: Vec<String>,
}

#[derive(Deserialize, Debug, Clone, Copy, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Planner {
    Off,
    Adaptive,
    Constrained,
}

#[derive(Deserialize, Debug, Clone, Copy, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum MemoryScope {
    Personal,
    Tenant,
}

#[derive(Deserialize, Debug, Clone, Copy, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Learning {
    Enabled,
    Reviewed,
    Off,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecuritySelection {
    pub permission_profile: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemorySelection {
    pub scope: MemoryScope,
    pub experience_learning: Learning,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelTiers {
    pub default: String,
    pub small: String,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PermissionPolicy {
    #[serde(default)]
    pub writable_roots: Option<Vec<std::path::PathBuf>>,
    #[serde(default)]
    pub external_effects: Option<BTreeSet<String>>,
    pub command: bool,
    pub network: bool,
    pub write: bool,
    pub approval_timeout_secs: i64,
}

pub struct LoadedProfile {
    pub revision: String,
    pub source: String,
    home: std::path::PathBuf,
    pub profile: ProfileFile,
    pub persona: String,
    pub permission: PermissionPolicy,
}

fn asset(home: &std::path::Path, path: &str, builtin: Option<&str>) -> Result<String> {
    use std::io::ErrorKind;
    match std::fs::read_to_string(home.join("profiles").join(path)) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == ErrorKind::NotFound => builtin
            .map(str::to_owned)
            .ok_or_else(|| anyhow::anyhow!("Unknown profile asset {path}")),
        Err(e) => Err(e.into()),
    }
}

fn identifier(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl LoadedProfile {
    pub fn load(home: &std::path::Path, id: &str, bundled: &str) -> Result<Self> {
        ensure!(identifier(id), "Invalid agent id");
        let source = asset(home, &format!("{id}.toml"), Some(bundled))?;
        let mut profile = ProfileFile::parse(&source)?;
        ensure!(
            profile.agent.id == id,
            "Profile identity differs from its filename"
        );
        let path = &profile.agent.persona;
        let file = path.strip_prefix("personas/").unwrap_or("");
        ensure!(
            !file.is_empty()
                && file.ends_with(".md")
                && file
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_')),
            "Invalid persona reference"
        );
        let persona = asset(
            home,
            path,
            match path.as_str() {
                "personas/jeeves.zh.md" => {
                    Some(include_str!("../../../profiles/personas/jeeves.zh.md"))
                }
                "personas/reconciliation.md" => {
                    Some(include_str!("../../../profiles/personas/reconciliation.md"))
                }
                _ => None,
            },
        )?;
        ensure!(!persona.trim().is_empty(), "Empty persona");
        let policy_id = &profile.security.permission_profile;
        ensure!(identifier(policy_id), "Invalid permission profile");
        let data = asset(
            home,
            &format!("permissions/{policy_id}.toml"),
            match policy_id.as_str() {
                "personal" => Some(include_str!("../../../profiles/permissions/personal.toml")),
                "restricted" => Some(include_str!(
                    "../../../profiles/permissions/restricted.toml"
                )),
                _ => None,
            },
        )?;
        let mut permission: PermissionPolicy = toml::from_str(&data)?;
        if let Some(roots) = &mut permission.writable_roots {
            for root in roots {
                ensure!(
                    root.is_absolute() && root.is_dir(),
                    "Permission root must be an existing absolute directory"
                );
                *root = root.canonicalize()?;
                ensure!(
                    root.parent().is_some(),
                    "Permission root cannot be the filesystem root"
                );
            }
        }
        ensure!(
            (1..=3600).contains(&permission.approval_timeout_secs),
            "Invalid approval timeout"
        );
        let revision = jeeves_kernel::workflow::digest(&[&source, &persona, &data]);
        profile.agent.version = format!("{}@{revision}", profile.agent.version);
        Ok(Self {
            home: home.to_owned(),
            revision,
            source,
            profile,
            persona,
            permission,
        })
    }
}

pub const PERSONAL: &str = include_str!("../../../profiles/jeeves.toml");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(default)]
    pub state: StateDeclaration,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub activation: Activation,
    #[serde(default)]
    pub requires: Requirements,
    id: String,
    version: String,
    pub provides: Provides,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateDeclaration {
    pub tables: BTreeSet<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provides {
    #[serde(default)]
    pub entry_tools: BTreeSet<String>,
    #[serde(default)]
    pub knowledge: BTreeSet<String>,
    #[serde(default)]
    pub skills: BTreeSet<String>,
    #[serde(default)]
    pub evals: BTreeMap<String, String>,
    #[serde(default)]
    workflows: BTreeSet<String>,
    tools: BTreeSet<String>,
    verifiers: BTreeSet<String>,
}

pub struct VerifierGroup<'a> {
    revision: String,
    members: Vec<&'a dyn VerifierContract>,
}

impl VerifierContract for VerifierGroup<'_> {
    fn revision(&self) -> &str {
        &self.revision
    }
    fn verify(
        &self,
        evidence: &[jeeves_kernel::domain::EvidenceRecord],
        artifacts: &[jeeves_kernel::domain::ArtifactRef],
    ) -> Result<jeeves_kernel::strategy::VerificationVerdict> {
        let mut result = jeeves_kernel::strategy::VerificationVerdict {
            passed: true,
            missing: Vec::new(),
            evidence_digests: Vec::new(),
        };
        for verifier in &self.members {
            let check = verifier.verify(evidence, artifacts)?;
            result.passed &= check.passed;
            result.missing.extend(check.missing);
            result.evidence_digests.extend(check.evidence_digests);
        }
        result.evidence_digests.sort();
        result.evidence_digests.dedup();
        Ok(result)
    }
}

#[derive(Default)]
pub struct CapabilityRegistry<'a> {
    packs: BTreeMap<String, CapabilityPackSpec>,
    verifiers: BTreeMap<String, (String, &'a dyn VerifierContract)>,
}

impl<'a> CapabilityRegistry<'a> {
    pub fn register_shared(&mut self, id: &str, verifier: &'a dyn VerifierContract) -> Result<()> {
        ensure!(!self.verifiers.contains_key(id), "Duplicate verifier {id}");
        self.verifiers.insert(id.into(), (String::new(), verifier));
        Ok(())
    }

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
                && !profile.agent.name.trim().is_empty()
                && profile.execution.max_steps > 0,
            "Invalid agent profile"
        );
        ensure!(
            !profile.verification.verifiers.is_empty()
                && profile
                    .verification
                    .verifiers
                    .iter()
                    .collect::<BTreeSet<_>>()
                    .len()
                    == profile.verification.verifiers.len(),
            "Expected unique verifier references"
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
        ensure!(
            profile.execution.checkpoint,
            "Durable execution requires checkpoints"
        );
        ensure!(
            matches!(profile.models.default.as_str(), "main" | "small")
                && matches!(profile.models.small.as_str(), "main" | "small"),
            "Unknown model tier"
        );
        ensure!(
            profile
                .capabilities
                .discovery
                .as_deref()
                .is_none_or(|d| d == "dynamic")
                && (profile.capabilities.discovery.is_none()
                    || profile.capabilities.list.is_empty()),
            "Choose dynamic discovery or a fixed list"
        );
        Ok(profile)
    }

    pub fn planner(&self) -> Planner {
        self.execution.planner
    }
    pub fn recovers(&self) -> bool {
        self.execution.recovery
    }
    pub fn dynamic(&self) -> bool {
        self.capabilities.discovery.is_some()
    }
    pub fn for_capability(mut self, id: &str, manifest: &Manifest) -> Result<Self> {
        ensure!(
            self.dynamic() || self.capabilities.list.iter().any(|c| c == id),
            "Disabled capability {id}"
        );
        ensure!(manifest.id == id, "Different capability manifest");
        self.verification
            .verifiers
            .retain(|v| v == "goal" || v == "evidence" || manifest.provides.verifiers.contains(v));
        self.capabilities.list = vec![id.into()];
        self.capabilities.discovery = None;
        Ok(self)
    }
    pub fn capabilities(&self) -> &[String] {
        &self.capabilities.list
    }
    pub fn verifiers(&self) -> &[String] {
        &self.verification.verifiers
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
    ) -> Result<(RunBinding, VerifierGroup<'a>)> {
        use anyhow::Context;
        ensure!(self.permits(mode_id), "Mode outside profile");
        let mut members = Vec::new();
        let mut revisions = Vec::new();
        for id in &self.verification.verifiers {
            let (capability, verifier) = registry
                .verifiers
                .get(id)
                .with_context(|| format!("Unknown verifier {id}"))?;
            ensure!(
                capability.is_empty()
                    || self.dynamic()
                    || self.capabilities.list.contains(capability),
                "Verifier {id} outside profile"
            );
            members.push(*verifier);
            revisions.push(format!("{id}@{}", verifier.revision()));
        }
        ensure!(!members.is_empty(), "Missing verifier");
        let revision = if members.len() == 1 {
            members[0].revision().into()
        } else {
            jeeves_kernel::workflow::digest(
                &revisions.iter().map(String::as_str).collect::<Vec<_>>(),
            )
        };
        let verifier = VerifierGroup { revision, members };
        ensure!(
            matches!(
                (mode_id, mode.kind()),
                ("autonomous", StrategyKind::ReAct)
                    | ("workflow", StrategyKind::Workflow)
                    | ("hybrid", StrategyKind::Hybrid)
            ),
            "Mode identity differs from registered implementation"
        );
        let ids = if self.dynamic() {
            registry.packs.keys().collect()
        } else {
            self.capabilities.list.iter().collect::<Vec<_>>()
        };
        let packs = ids
            .into_iter()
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
            profile.bind(owner, mode, &packs, grants, &verifier)?,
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
                && (self.dynamic() || self.capabilities.list.contains(&pack.id)),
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
        (self.dynamic() || self.capabilities.list.iter().any(|id| id == capability))
            && self.verification.verifiers.iter().any(|id| id == verifier)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Behavior {
    pub revision: String,
    pub verifiers: BTreeSet<String>,
    pub effects: BTreeMap<String, String>,
    pub dynamic: bool,
    pub permission: PermissionPolicy,
    pub persona: Option<String>,
    pub planner: Planner,
    pub recovery: bool,
    pub memory_scope: MemoryScope,
    pub learning: Learning,
    pub default_small: bool,
    pub small_main: bool,
    pub capabilities: BTreeSet<String>,
}

impl LoadedProfile {
    pub fn personal(home: &std::path::Path) -> Result<Self> {
        let loaded = Self::load(home, "jeeves", PERSONAL)?;
        let p = &loaded.profile;
        ensure!(
            p.default_mode() == "autonomous",
            "Personal chat requires Autonomous mode"
        );
        Ok(loaded)
    }

    pub fn manifest(&self, bundled: &str) -> Result<String> {
        let original = Manifest::parse(bundled)?;
        let (source, _) = original.resolve(&self.home, bundled)?;
        Ok(source)
    }

    pub fn graph<'a>(
        &self,
        capability: &str,
        manifest: &str,
        effect: &str,
        resolve: impl FnOnce(&str) -> Result<&'a str>,
    ) -> Result<String> {
        ensure!(
            self.permission
                .external_effects
                .as_ref()
                .is_none_or(|set| set.contains(effect)),
            "Permission policy denies external effect {effect}"
        );
        let path = self.profile.effect_workflow(effect, capability, manifest)?;
        let contents = match std::fs::read_to_string(
            self.home.join("capabilities").join(capability).join(path),
        ) {
            Ok(source) => source,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => resolve(path)?.to_owned(),
            Err(e) => return Err(e.into()),
        };
        let graph: jeeves_kernel::graph::Graph = serde_json::from_str(&contents)?;
        let pack = Manifest::parse(manifest)?;
        use jeeves_kernel::graph::Node;
        for node in graph.nodes.values() {
            let tool = match node {
                Node::Action { tool, .. }
                | Node::Approval { tool, .. }
                | Node::Agent { tool, .. } => tool,
                _ => continue,
            };
            ensure!(
                pack.provides.tools.contains(tool),
                "Workflow tool {tool} disabled"
            );
        }
        ensure!(
            pack.provides
                .verifiers
                .iter()
                .any(|v| self.profile.verifiers().contains(v)),
            "Workflow verifier unavailable"
        );
        Ok(contents)
    }

    pub fn behavior(&self) -> Behavior {
        Behavior {
            revision: self.revision.clone(),
            verifiers: self.profile.verifiers().iter().cloned().collect(),
            effects: self.profile.execution.effects.clone(),
            dynamic: self.profile.dynamic(),
            permission: self.permission.clone(),
            persona: (self.persona != include_str!("../../../profiles/personas/jeeves.zh.md"))
                .then(|| self.persona.clone()),
            planner: self.profile.planner(),
            recovery: self.profile.recovers(),
            memory_scope: self.profile.memory.scope,
            learning: self.profile.memory.experience_learning,
            default_small: self.profile.models.default == "small",
            small_main: self.profile.models.small == "main",
            capabilities: self.profile.capabilities().iter().cloned().collect(),
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Activation {
    #[serde(default)]
    pub commands: Vec<String>,
    #[serde(default)]
    pub intents: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Requirements {
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
}

#[derive(Default)]
pub struct PackContext {
    pub knowledge: Vec<String>,
    pub skills: Vec<String>,
}

pub struct PackCatalog {
    assets: BTreeMap<(String, String), String>,
    pub revision: String,
    installed_tools: BTreeSet<String>,
    manifests: BTreeMap<String, Manifest>,
}

impl Manifest {
    pub fn parse(source: &str) -> Result<Self> {
        let manifest: Self = toml::from_str(source)?;
        for (root, entries) in [
            (
                "evals/",
                manifest.provides.evals.values().collect::<Vec<_>>(),
            ),
            ("knowledge/", manifest.provides.knowledge.iter().collect()),
            ("skills/", manifest.provides.skills.iter().collect()),
            ("workflows/", manifest.provides.workflows.iter().collect()),
        ] {
            for entry in entries {
                ensure!(
                    entry.starts_with(root)
                        && std::path::Path::new(entry)
                            .components()
                            .all(|c| matches!(c, std::path::Component::Normal(_))),
                    "Invalid capability asset {entry}"
                );
            }
        }
        Ok(manifest)
    }
    fn resolve(self, home: &std::path::Path, bundled: &str) -> Result<(String, Self)> {
        let id = self.id.clone();
        let path = home.join("capabilities").join(&id).join("capability.toml");
        match std::fs::read_to_string(&path) {
            Ok(source) => {
                let m = Manifest::parse(&source)?;
                ensure!(
                    m.id == id
                        && m.state.tables == self.state.tables
                        && m.version == self.version
                        && m.provides.entry_tools.is_subset(&self.provides.entry_tools)
                        && m.provides.tools.is_subset(&self.provides.tools)
                        && m.provides.verifiers.is_subset(&self.provides.verifiers)
                        && m.provides.knowledge.is_subset(&self.provides.knowledge)
                        && m.provides.skills.is_subset(&self.provides.skills)
                        && m.provides.evals.iter().all(|(kind, path)| self
                            .provides
                            .evals
                            .get(kind)
                            == Some(path))
                        && m.provides.workflows.is_subset(&self.provides.workflows)
                        && m.requires.tools == self.requires.tools
                        && m.requires.permissions == self.requires.permissions,
                    "Capability override exceeds installed implementation: {id}"
                );
                Ok((source, m))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((bundled.to_owned(), self)),
            Err(e) => Err(e.into()),
        }
    }
}

impl PackCatalog {
    pub fn load(home: &std::path::Path, bundled: &[&str]) -> Result<Self> {
        let mut manifests = BTreeMap::new();
        let mut revisions = BTreeMap::new();
        let mut commands = BTreeSet::new();
        let mut installed_tools = BTreeSet::new();
        for source in bundled {
            let original = Manifest::parse(source)?;
            let id = original.id.clone();
            installed_tools.extend(original.provides.entry_tools.iter().cloned());
            ensure!(identifier(&id), "Invalid capability id {id}");
            let (effective, manifest) = original.resolve(home, source)?;
            revisions.insert(id.clone(), jeeves_kernel::workflow::digest(&[&effective]));
            for cmd in &manifest.activation.commands {
                ensure!(
                    cmd.starts_with('/') && commands.insert(cmd.clone()),
                    "Duplicate or invalid command {cmd}"
                );
            }
            ensure!(
                manifests.insert(id, manifest).is_none(),
                "Duplicate capability id"
            );
        }
        Ok(Self {
            revision: jeeves_kernel::workflow::digest(&[&serde_json::to_string(&revisions)?]),
            manifests,
            assets: BTreeMap::new(),
            installed_tools,
        })
    }
    pub fn validate(&self, behavior: &Behavior) -> Result<()> {
        for id in &behavior.capabilities {
            ensure!(self.manifests.contains_key(id), "Unknown capability {id}");
        }
        let active = self
            .manifests
            .iter()
            .filter(|(id, _)| behavior.dynamic || behavior.capabilities.contains(*id));
        let mut verifiers = BTreeSet::from([String::from("goal"), String::from("evidence")]);
        let mut workflows = BTreeSet::new();
        for (_, manifest) in active {
            verifiers.extend(manifest.provides.verifiers.iter().cloned());
            workflows.extend(manifest.provides.workflows.iter().cloned());
        }
        for id in &behavior.verifiers {
            ensure!(verifiers.contains(id), "Unregistered verifier {id}");
        }
        for path in behavior.effects.values() {
            ensure!(workflows.contains(path), "Unavailable workflow {path}");
        }
        Ok(())
    }

    pub fn load_assets(
        mut self,
        home: &std::path::Path,
        builtins: &[(&str, &str, &str)],
    ) -> Result<Self> {
        for (id, manifest) in &self.manifests {
            for path in manifest
                .provides
                .knowledge
                .iter()
                .chain(&manifest.provides.skills)
                .chain(&manifest.provides.workflows)
            {
                let bundle = builtins
                    .iter()
                    .find(|(pack, file, _)| *pack == id && *file == path);
                let user = home.join("capabilities").join(id).join(path);
                let body = match std::fs::read_to_string(user) {
                    Ok(text) => text,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => bundle
                        .map(|(_, _, data)| data.to_string())
                        .ok_or_else(|| anyhow::anyhow!("Missing capability asset {id}/{path}"))?,
                    Err(e) => return Err(e.into()),
                };
                ensure!(
                    !body.trim().is_empty(),
                    "Empty capability asset {id}/{path}"
                );
                self.revision = jeeves_kernel::workflow::digest(&[&self.revision, id, path, &body]);
                self.assets.insert((id.clone(), path.clone()), body);
            }
        }
        Ok(self)
    }

    fn selected(
        &self,
        behavior: Option<&Behavior>,
        message: Option<&str>,
        contextual: bool,
    ) -> Vec<(&String, &Manifest)> {
        let explicit = message
            .and_then(|s| s.split_whitespace().next())
            .and_then(|cmd| {
                self.manifests
                    .iter()
                    .find(|(_, m)| m.activation.commands.iter().any(|c| c == cmd))
                    .map(|(id, _)| id)
            });
        let text = message.unwrap_or_default().to_lowercase();
        self.manifests
            .iter()
            .filter(|(id, manifest)| {
                let in_scope = behavior.is_none_or(|b| {
                    (b.dynamic || b.capabilities.contains(*id))
                        && (b.permission.network
                            || !manifest
                                .requires
                                .permissions
                                .iter()
                                .any(|p| p == "network.read"))
                });
                let discover = contextual || behavior.is_some_and(|b| b.dynamic);
                in_scope
                    && (!discover
                        || match explicit {
                            Some(command_pack) => command_pack == *id,
                            None => manifest
                                .activation
                                .intents
                                .iter()
                                .any(|i| text.contains(&i.to_lowercase())),
                        })
            })
            .collect()
    }

    pub fn recognizes_command(&self, id: &str, behavior: Option<&Behavior>, message: &str) -> bool {
        let command = message.split_whitespace().next();
        self.selected(behavior, Some(message), false)
            .into_iter()
            .any(|(key, m)| {
                key == id
                    && m.activation
                        .commands
                        .iter()
                        .any(|c| Some(c.as_str()) == command)
            })
    }

    pub fn context(&self, behavior: Option<&Behavior>, message: &str) -> PackContext {
        let mut context = PackContext::default();
        for (id, m) in self.selected(behavior, Some(message), true) {
            for (paths, target) in [
                (&m.provides.knowledge, &mut context.knowledge),
                (&m.provides.skills, &mut context.skills),
            ] {
                target.extend(
                    paths
                        .iter()
                        .filter_map(|p| self.assets.get(&(id.clone(), p.clone())))
                        .cloned(),
                );
            }
        }
        context
    }

    pub fn excluded_tools(
        &self,
        behavior: Option<&Behavior>,
        message: Option<&str>,
    ) -> BTreeSet<String> {
        let allowed = self
            .selected(behavior, message, false)
            .into_iter()
            .flat_map(|(_, m)| m.provides.entry_tools.iter().cloned())
            .collect();
        self.installed_tools.difference(&allowed).cloned().collect()
    }
}

#[cfg(test)]
#[path = "profile_tests.rs"]
mod tests;
