//! `jeeves-tool-api` — the tool contract every capability crate builds against.
//!
//! A tool is three things: a model-readable name + description, a JSON schema for
//! arguments, and a Rust function that actually runs it. This crate owns that shape
//! ([`Tool`], [`ToolCtx`]), the table that runs them ([`ToolRegistry`]) and the seams a host
//! plugs into (approval, permissions, resources, jobs, browser, desktop, edit checks,
//! lifecycle hooks). The built-in tools live in `jeeves-tools`; MCP, connectors, device
//! hosts, hooks and packs depend on this crate as peers instead of on the built-ins.
//!
//! **On failure, return the error as text to the model instead of crashing the loop.**
//! Seeing the error, the model can take another path or explain to the user — far
//! better than failing the whole turn.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use anyhow::Result;
pub use jeeves_kernel::evidence::ToolOutput;
use jeeves_model::ToolSchema;
use jeeves_state::{Chat, Episodes, Facts};
use serde_json::Value;

pub mod approval;
mod arg_coerce;
pub mod browser;
mod calibration;
pub mod computer_use;
pub mod edit_checks;
pub mod evidence;
pub mod file_seen;
mod gateway;
pub mod hooks;
pub mod jobs;
pub mod names;
pub mod patch_grammar;
pub mod paths;
pub mod permissions;
pub mod resources;
mod tool_name;
pub mod web_source;
pub mod web_turn;

pub use web_turn::{TurnLimits, WebReadCapture};

/// Host notification that a tool cannot establish its external outcome.
pub type UncertainSink = Arc<dyn Fn(&str) + Send + Sync>;

/// The host environment available to tool handlers.
#[derive(Clone)]
pub struct ToolCtx {
    /// Host-only signal that an external operation may have committed without a receipt.
    pub on_uncertain: Option<UncertainSink>,
    /// Host-acquired mutation permit, shared with any background child.
    pub resource_lease: Option<resources::Lease>,
    /// Canonical, host-assigned Git worktree for an isolated coding task.
    pub worktree: Option<PathBuf>,
    /// Execution identity assigned by the host; never supplied by tool arguments.
    pub task_run_id: Option<String>,
    /// Checkpoint round and tool invocation supplied by the loop, stable on resume.
    pub invocation_id: Option<String>,
    /// Checks that run after each edit (host-implemented). `None` = none declared.
    pub edit_checks: Option<Arc<dyn edit_checks::EditChecks>>,
    pub facts: Facts,
    pub episodes: Episodes,
    pub chat: Chat,
    pub home: PathBuf,
    /// This turn's working directory (session-level working-directory). None = process cwd.
    /// exec's fallback chain: args.cwd > cwd > process cwd; read_file/list_dir resolve against it too.
    pub cwd: Option<PathBuf>,
    /// Which session this turn belongs to. Logs and spills attribute by it (a subagent gets
    /// its own name, so "who produced this oversized result" stays traceable).
    pub session_id: String,
    /// Is there someone to ask for approval? `None` = no (subagent, `runtime.approval=never`,
    /// or a caller with no interactive surface) — actions needing approval are denied
    /// outright, per `approval.rs`'s "deny by default".
    pub approval: Option<Arc<dyn crate::approval::ApprovalBroker>>,
    /// Background job host. `None` = off (it toggles with `runtime.exec_enabled`).
    pub jobs: Option<Arc<dyn crate::jobs::JobRegistry>>,
    /// Host-controlled desktop window. `None` = no helper installed.
    pub computer_use: Option<Arc<dyn crate::computer_use::ComputerUseHost>>,
    /// This turn's web-search budget ([`TurnLimits`]). Created once per turn
    /// and shared by every clone of the ctx, so the counter survives across the
    /// turn's tool calls; a fresh turn gets a fresh budget.
    pub turn_limits: Arc<TurnLimits>,
    /// How `find_tools` widens this session's tool table (`runtime.tool_policy=deferred`).
    /// `None` = the table is complete already, and the tool says so.
    pub activate: Option<Activator>,
    /// Live output while a tool is still running (`run_command` pipes its stdout here).
    ///
    /// `None` = nobody is watching (CLI, eval, a background job) — the tool just collects and
    /// returns. The final result is **always** the tool's return value; deltas are a progress
    /// feed for a human, never the answer, so a dropped chunk costs nothing but a repaint.
    pub on_delta: Option<DeltaSink>,
    /// Invocation-local receipt slot, installed by the registry for observed web calls.
    /// Not sent to the model or reconstructed from tool output text.
    #[doc(hidden)]
    pub web_receipt: Option<Arc<WebReadCapture>>,
    /// Maximum tool set inherited by a delegated run, frozen before model execution.
    pub tenant_memory: bool,
    pub delegation_tools: Option<Arc<std::collections::BTreeSet<String>>>,
}

#[cfg(feature = "test-support")]
impl ToolCtx {
    /// A tool context backed by the supplied stores with no optional host capabilities.
    pub fn fixture(pool: sqlx::SqlitePool, home: PathBuf, session: &str) -> Self {
        Self {
            on_uncertain: None,
            resource_lease: None,
            worktree: None,
            task_run_id: None,
            invocation_id: None,
            edit_checks: None,
            activate: None,
            cwd: None,
            approval: None,
            jobs: None,
            computer_use: None,
            turn_limits: Arc::default(),
            session_id: session.to_string(),
            facts: jeeves_state::Facts::new(pool.clone()),
            episodes: jeeves_state::Episodes::new(pool.clone()),
            chat: jeeves_state::Chat::new(pool),
            home,
            on_delta: None,
            tenant_memory: false,
            delegation_tools: None,
            web_receipt: None,
        }
    }
}

/// One chunk of live tool output. `Fn` and not a stream: the consumer is a notification sink
/// (SSE) that must not block the tool, and backpressure on a human's screen is meaningless.
pub type DeltaSink = Arc<dyn Fn(&str) + Send + Sync>;

pub type BoxFut = Pin<Box<dyn std::future::Future<Output = Result<String>> + Send>>;
pub type Handler = Arc<dyn Fn(ToolCtx, Value) -> BoxFut + Send + Sync>;

pub use jeeves_protocol::ToolEffect;

#[derive(Clone)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub handler: Handler,
}

/// The schema shape must match what the provider expects; convert once, here.
impl Tool {
    pub fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: self.name.clone(),
            description: self.description.clone(),
            input_schema: self.input_schema.clone(),
        }
    }
}

/// Direct workspace operations and owner-enabled delegation in the authorized view.
const CORE_TOOLS: &[&str] = &[
    "apply_patch",
    names::DELEGATE_TASK,
    "edit",
    "find_tools",
    "glob",
    "grep",
    "job",
    "read_file",
    "run_command",
    "write_file",
];

/// One session's deferred-tool activation set (`runtime.tool_policy=deferred`).
///
/// A named type because the shape is genuinely nested (session map → set) and the nesting
/// says nothing at the use site: `Arc<Mutex<BTreeSet<String>>>` four times in a signature
/// reads as punctuation, not meaning.
pub type ActivationSet = Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>;

/// Activates deferred tools for one session, by search query. The registry hands it out;
/// `find_tools` calls it. Returns the names it opened (empty = nothing matched).
pub type Activator = Arc<dyn Fn(&str) -> Vec<String> + Send + Sync>;

#[derive(Clone, Default)]
pub struct ToolRegistry {
    workspace_reader: Option<Handler>,
    evidence_origins: BTreeMap<String, evidence::Origin>,
    evidence_reads: Option<Arc<jeeves_protocol::EvidenceReads>>,
    policy: Option<Arc<dyn permissions::ExecutionPolicy>>,
    resources: Option<Arc<dyn resources::ResourceCoordinator>>,
    tools: BTreeMap<String, Arc<Tool>>,
    /// Each tool's **precompiled** argument validator. Compiled once at registration, zero parsing at call time.
    ///
    /// The outer `Option` is "is this tool in the table", the inner is "does its schema compile":
    /// an MCP server may report a broken schema; then skip validation and run anyway —
    /// a broken remote schema must not make a tool unusable (but say so in the startup log;
    /// silently skipping validation makes people think arguments were checked).
    validators: BTreeMap<String, Option<jsonschema::Validator>>,
    /// Names whose schema stays out of the request until this session activates them.
    /// Empty means every registered schema is visible.
    ///
    /// Hiding a schema is a **token** decision, never a permission one: an activated tool is
    /// still subject to its switch and its approval gate, and a deferred tool is still
    /// callable by name — the table is what the model is shown, not what it may do.
    deferred: std::collections::BTreeSet<String>,
    /// Activated names. Per session, hence a shared cell rather than a set on the registry:
    /// the loop holds `&ToolRegistry` while `find_tools` must mutate this through `ToolCtx`.
    activated: Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>,
    /// Tools that must run **alone**. The loop turns each into a barrier: calls before it
    /// finish first, calls after it wait. Writes, exec, subagents and approval-carrying tools
    /// land here, so two writes never interleave and at most one approval card is up.
    exclusive: std::collections::BTreeSet<String>,
    /// Declared external effects. Absent means `Write` (the conservative default).
    effects: BTreeMap<String, ToolEffect>,
    /// Browser write actions are refused before the approval gate. Copied with the registry,
    /// so a subagent inherits the restriction and cannot widen it.
    browser_view_only: bool,
    /// The owner's lifecycle hooks (`<home>/hooks.json`). Copied with the registry, so every
    /// view and every subagent table fires the same set. `None` = no hooks installed.
    hooks: Option<Arc<dyn hooks::ToolHooks>>,
}

impl ToolRegistry {
    /// Install the owner's lifecycle hooks for this registry and every copy made after it.
    pub fn set_hooks(&mut self, hooks: Arc<dyn hooks::ToolHooks>) {
        self.hooks = Some(hooks);
    }
    /// The installed lifecycle hooks, for the events that fire outside a tool call.
    pub fn hooks(&self) -> Option<&Arc<dyn hooks::ToolHooks>> {
        self.hooks.as_ref()
    }
    pub fn set_execution_policy(&mut self, policy: Arc<dyn permissions::ExecutionPolicy>) {
        self.policy = Some(policy);
    }
    /// Make browser write actions read-only for this registry and every copy of it.
    pub fn set_browser_view_only(&mut self) {
        self.browser_view_only = true;
    }
    /// A view-only registry refuses `browser_act` write kinds before authorization.
    pub fn browser_view_only(&self) -> bool {
        self.browser_view_only
    }
    /// Share one mutation coordinator across session copies of this registry.
    pub fn set_resources(&mut self, coordinator: Arc<dyn resources::ResourceCoordinator>) {
        self.resources = Some(coordinator);
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// An empty table that keeps this one's execution policy and mutation coordinator, for a
    /// view that registers its own tools but must still pass the same gates.
    pub fn empty_like(&self) -> Self {
        Self {
            policy: self.policy.clone(),
            resources: self.resources.clone(),
            ..Self::default()
        }
    }

    /// The handler the host gateway reads workspace files through (the built-in `read_file`).
    pub fn set_workspace_reader(&mut self, reader: Handler) {
        self.workspace_reader = Some(reader);
    }

    /// Wrap one registered tool's handler in place; a missing name changes nothing.
    pub fn wrap_handler(&mut self, name: &str, wrap: impl FnOnce(Handler) -> Handler) {
        if let Some(tool) = self.tools.get_mut(name) {
            let tool = Arc::make_mut(tool);
            tool.handler = wrap(tool.handler.clone());
        }
    }

    /// Remove a tool and its registration metadata from this view.
    pub fn remove(&mut self, name: &str) {
        self.evidence_origins.remove(name);
        self.tools.remove(name);
        self.validators.remove(name);
        self.effects.remove(name);
        self.deferred.remove(name);
        self.exclusive.remove(name);
    }

    /// Retain only tools matching `keep` along with their registration metadata.
    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.tools.retain(|name, _| keep(name));
        self.evidence_origins
            .retain(|name, _| self.tools.contains_key(name));
        self.validators
            .retain(|name, _| self.tools.contains_key(name));
        self.effects.retain(|name, _| self.tools.contains_key(name));
        self.deferred.retain(|name| self.tools.contains_key(name));
        self.exclusive.retain(|name| self.tools.contains_key(name));
    }

    pub fn without(&self, name: &str) -> Self {
        let mut copy = self.clone();
        copy.remove(name);
        copy
    }

    /// A copy with every **exclusive** tool removed — the table a batched subagent gets.
    ///
    /// Why remove instead of serialize: four subagents run at once, each in its own loop, so the
    /// parent's barrier cannot reach them. Two of them writing the same directory means the last
    /// writer wins — silently. Taking the write/exec tools away makes "batch = read-only" a fact
    /// of the tool table rather than a rule someone has to remember.
    ///
    /// Both maps are trimmed together: a validator without a tool (or the reverse) is a table
    /// that half-exists, which is exactly the kind of inconsistency nobody debugs later.
    pub fn readonly(&self) -> Self {
        let mut copy = self.clone();
        for name in &self.exclusive {
            copy.remove(name);
        }
        copy.deferred.retain(|name| copy.tools.contains_key(name));
        copy
    }

    pub fn register(&mut self, tool: Tool) {
        self.register_with_effect(tool, ToolEffect::Write);
    }

    /// Register with an explicit side-effect class. An undeclared tool is a `Write`, never a read.
    pub fn register_with_effect(&mut self, tool: Tool, effect: ToolEffect) {
        if self.tools.contains_key(&tool.name) {
            eprintln!(
                "(jeeves) the tool name '{}' is already taken; the later registration is refused (it does not overwrite the existing one)",
                tool.name
            );
            return;
        }
        let validator = match jsonschema::validator_for(&tool.input_schema) {
            Ok(validator) => Some(validator),
            Err(e) => {
                eprintln!(
                    "(jeeves) tool '{}' has an input_schema that does not compile ({e}) — its arguments are not validated",
                    tool.name
                );
                None
            }
        };
        self.validators.insert(tool.name.clone(), validator);
        self.effects.insert(tool.name.clone(), effect);
        self.tools.insert(tool.name.clone(), Arc::new(tool));
    }

    /// Register a tool that must run **alone** (write / exec / subagent / anything that asks
    /// a human). A read-only tool registered normally may share a batch with other read-only
    /// calls; this one is always a barrier.
    ///
    /// The flag lives on the registry rather than on `Tool` because it is a scheduling
    /// property of this table, not of the implementation: the same MCP tool may be one or the
    /// other depending on where it was mounted.
    pub fn register_exclusive(&mut self, tool: Tool) {
        self.register_exclusive_with_effect(tool, ToolEffect::Write);
    }

    pub fn register_exclusive_with_effect(&mut self, tool: Tool, effect: ToolEffect) {
        self.exclusive.insert(tool.name.clone());
        self.register_with_effect(tool, effect);
    }

    /// Unknown tools are a write: absence of a declaration never widens permission.
    pub fn effect(&self, name: &str) -> ToolEffect {
        self.effects.get(name).copied().unwrap_or(ToolEffect::Write)
    }

    /// Must this call run alone? Unknown names are not exclusive — they fail fast as text,
    /// and a made-up name must not change scheduling.
    pub fn is_exclusive(&self, name: &str) -> bool {
        self.exclusive.contains(name)
            || (self.policy.is_some()
                && !self.effect(name).is_read()
                && !permissions::proven_read(name))
    }

    pub fn get(&self, name: &str) -> Option<&Tool> {
        self.tools.get(name).map(Arc::as_ref)
    }

    pub fn registered_name<'a>(&self, name: &'a str) -> Option<std::borrow::Cow<'a, str>> {
        if self.tools.contains_key(name) {
            Some(std::borrow::Cow::Borrowed(name))
        } else {
            tool_name::resolve(name, self.tools.keys().map(String::as_str))
                .map(std::borrow::Cow::Owned)
        }
    }

    pub fn names(&self) -> Vec<&str> {
        self.tools.keys().map(String::as_str).collect()
    }

    /// A per-session copy: same tools, fresh activation set.
    ///
    /// Per session on purpose — "I showed the model the calendar schema" is a fact about
    /// this conversation, and one session's discovery must not quietly widen another's request.
    pub fn session_view(&self) -> Self {
        self.session_view_with(Arc::new(std::sync::Mutex::new(Default::default())))
    }

    /// A view over an **existing** activation set.
    ///
    /// `find_tools` is called in one turn and its result lands in the next, so the set has
    /// to outlive a single turn. The caller (app-server) owns the per-session cell; a fresh
    /// registry on every turn would make the model rediscover the same tool every message —
    /// strictly worse than the eager table it replaced.
    pub fn session_view_with(&self, activated: ActivationSet) -> Self {
        let mut view = self.clone();
        view.activated = activated;
        view
    }

    /// Apply the schema policy to this authorized view and bind discovery if it has tools to hide.
    ///
    /// Readers for supplied context stay visible for this turn only. Exact names win; otherwise prefer name matches and
    /// open at most three schemas per request.
    pub fn configure_discovery(
        &mut self,
        policy: &str,
        context_tools: &[&str],
    ) -> Option<Activator> {
        self.deferred.clear();
        if policy != "deferred" || self.get("find_tools").is_none() {
            return None;
        }
        self.deferred.extend(
            self.tools
                .keys()
                .filter(|name| {
                    !CORE_TOOLS.contains(&name.as_str()) && !context_tools.contains(&name.as_str())
                })
                .cloned(),
        );
        if self.deferred.is_empty() {
            return None;
        }
        let catalogue: Vec<(String, String)> = self
            .tools
            .values()
            .map(|tool| (tool.name.clone(), tool.description.to_lowercase()))
            .collect();
        let deferred = self.deferred.clone();
        let activated = self.activated.clone();
        Some(Arc::new(move |query: &str| {
            let Ok(mut set) = activated.lock() else {
                return Vec::new();
            };
            let needle = query.trim().to_lowercase();
            if needle.contains(',')
                || catalogue
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case(&needle))
            {
                let names: Option<std::collections::BTreeSet<_>> = needle
                    .split(',')
                    .map(|part| {
                        catalogue
                            .iter()
                            .find(|(name, _)| name.eq_ignore_ascii_case(part.trim()))
                            .map(|(name, _)| name.clone())
                    })
                    .collect();
                let Some(names) = names else {
                    return Vec::new();
                };
                set.extend(names.intersection(&deferred).cloned());
                return names.into_iter().collect();
            }
            let words: std::collections::BTreeSet<_> = needle.split_whitespace().collect();
            let mut ranked: Vec<_> = catalogue
                .iter()
                .filter(|(name, _)| deferred.contains(name) && !set.contains(name))
                .filter_map(|(name, desc)| {
                    let lower_name = name.to_lowercase();
                    let names = words
                        .iter()
                        .filter(|word| lower_name.contains(**word))
                        .count();
                    let descriptions = words.iter().filter(|word| desc.contains(**word)).count();
                    (names + descriptions > 0)
                        .then_some((std::cmp::Reverse((names, descriptions)), name))
                })
                .collect();
            ranked.sort_unstable();
            let hit: Vec<_> = ranked
                .into_iter()
                .take(3)
                .map(|(_, name)| name.clone())
                .collect();
            set.extend(hit.iter().cloned());
            hit
        }))
    }

    /// Schemas visible to the model, including tools activated in this session.
    pub fn schemas(&self) -> Vec<ToolSchema> {
        let activated = self
            .activated
            .lock()
            .map(|set| set.clone())
            .unwrap_or_default();
        self.tools
            .values()
            .filter(|tool| !self.deferred.contains(&tool.name) || activated.contains(&tool.name))
            .map(|tool| {
                let mut schema = tool.schema();
                if schema.name == "find_tools" {
                    let mut hidden = self.deferred.difference(&activated);
                    let listed: Vec<_> = hidden.by_ref().take(24).map(String::as_str).collect();
                    if listed.is_empty() {
                        schema.description =
                            "All authorized schemas are already visible.".to_string();
                    } else {
                        schema.description.push_str(" Available to open: ");
                        schema.description.push_str(&listed.join(", "));
                        let remaining = hidden.count();
                        if remaining > 0 {
                            use std::fmt::Write as _;
                            let _ = write!(
                                schema.description,
                                " (+{remaining} more; search by keyword)"
                            );
                        }
                    }
                }
                schema
            })
            .collect()
    }

    /// Apply the current session policy and writer permit to a tool or a host-run acceptance check.
    pub async fn admit_call(
        &self,
        ctx: &mut ToolCtx,
        name: &str,
        args: &Value,
    ) -> Result<(), String> {
        if let Some(reads) = &self.evidence_reads
            && !reads
                .get(name)
                .zip(args.as_object())
                .is_some_and(|(allowed, args)| allowed.contains(args))
        {
            return Err("Read arguments are outside the owner's evidence scope".into());
        }
        if self.browser_view_only && name == "browser_act" {
            let kind = args["kind"].as_str();
            if !matches!(kind, Some("navigate" | "scroll")) {
                return Err(
                    "browser_act is view-only for this session; navigate and scroll are allowed, clicks, fills and other writes are refused before approval"
                        .into(),
                );
            }
        }
        if self.browser_view_only && name == "browser_batch" {
            let steps = args["steps"].as_array().ok_or_else(|| {
                "browser_batch requires a steps array even in view-only mode".to_string()
            })?;
            if steps
                .iter()
                .any(|step| !matches!(step["kind"].as_str(), Some("navigate" | "scroll")))
            {
                return Err(
                    "browser_batch is view-only for this session; navigate and scroll steps are allowed, clicks, fills and other writes are refused before approval"
                        .into(),
                );
            }
        }
        let ticket = if let Some(policy) = &self.policy {
            Some(
                policy
                    .authorize(
                        ctx.clone(),
                        name.to_owned(),
                        self.effect(name),
                        args.clone(),
                    )
                    .await?,
            )
        } else {
            None
        };
        if ticket.as_ref().is_some_and(|ticket| ticket.approved) {
            ctx.approval = Some(Arc::new(permissions::ApprovedInvocation));
        }
        let steering = name == "task" && args["action"] == "continue";
        let controls_owned_job = name == "job" && ctx.jobs.is_some();
        if ctx.resource_lease.is_none()
            && self.is_exclusive(name)
            && name != names::DELEGATE_TASK
            && !steering
            && !controls_owned_job
            && let Some(resources) = &self.resources
        {
            ctx.resource_lease = Some(resources.acquire(name, ctx.worktree.as_deref()).await?);
        }
        if let (Some(policy), Some(ticket)) = (&self.policy, ticket) {
            policy.validate(&ctx.session_id, ticket.revision)?;
        }
        Ok(())
    }

    /// Run one call. **Never returns Err** — errors become text the model can read.
    /// Unknown tools too; the model can correct itself.
    pub async fn execute(&self, ctx: ToolCtx, name: &str, args: Value) -> String {
        self.execute_result(ctx, name, args).await.text
    }

    /// Run through the normal registry gate, returning host-owned web provenance separately.
    pub async fn execute_observed(
        &self,
        mut ctx: ToolCtx,
        name: &str,
        args: Value,
    ) -> (ToolOutput, Option<jeeves_kernel::evidence::WebReceipt>) {
        if !matches!(name, "search_web" | "fetch_url") {
            return (self.execute_result(ctx, name, args).await, None);
        }
        let slot = Arc::new(WebReadCapture::default());
        ctx.web_receipt = Some(slot.clone());
        let output = self.execute_result(ctx, name, args).await;
        let receipt = output.success.then(|| slot.get().cloned()).flatten();
        (output, receipt)
    }

    pub async fn execute_result(&self, mut ctx: ToolCtx, name: &str, args: Value) -> ToolOutput {
        let Some(registered) = self.registered_name(name) else {
            return ToolOutput::failure(format!(
                "Error: no tool named '{name}'. Available: {}",
                self.names().join(", ")
            ));
        };
        if registered != name {
            eprintln!(
                "(jeeves) the model called '{name}'; running the registered tool '{registered}'"
            );
        }
        let name = registered.as_ref();
        let tool = &self.tools[name];

        if let Some(why) = jeeves_model::malformed_tool_input(&args) {
            return ToolOutput::failure(format!("Error: {name}: {why}"));
        }

        let mut args = args;
        if let Some(Some(validator)) = self.validators.get(name)
            && let Err(why) = describe_violations(validator, &args)
        {
            match arg_coerce::coerce(&tool.input_schema, &args)
                .filter(|(repaired, _)| validator.is_valid(repaired))
            {
                Some((repaired, keys)) => {
                    eprintln!(
                        "(jeeves) {name}: arguments {} arrived as strings; parsed them to the schema's types and ran the call",
                        keys.join(", ")
                    );
                    args = repaired;
                }
                None => {
                    return ToolOutput::failure(format!(
                        "Error: the arguments do not match the {name} schema — {why}. Rewrite the input to satisfy the schema."
                    ));
                }
            }
        }

        let mut notes = Vec::new();
        if let Some(hooks) = &self.hooks {
            let decided = hooks.before_call(&ctx, name, &args).await;
            if let Some(reason) = decided.blocked {
                return ToolOutput::failure(format!(
                    "Error: a lifecycle hook blocked {name}: {reason}"
                ));
            }
            notes = decided.notes;
            if let Some(rewritten) = decided.input {
                if let Some(Some(validator)) = self.validators.get(name)
                    && let Err(why) = describe_violations(validator, &rewritten)
                {
                    return ToolOutput::failure(format!(
                        "Error: a lifecycle hook rewrote the {name} input into one that does not match its schema — {why}. The call did not run."
                    ));
                }
                eprintln!("(jeeves) a lifecycle hook rewrote the {name} input");
                args = rewritten;
            }
        }

        if let Err(why) = file_seen::check_call(&ctx, name, &args) {
            return ToolOutput::failure(format!("Error: {name} failed: {why}"));
        }

        if let Err(reason) = self.admit_call(&mut ctx, name, &args).await {
            return ToolOutput::failure(format!("Error: {reason}"));
        }
        let hook_ctx = self.hooks.as_ref().map(|_| ctx.clone());
        let outcome = (tool.handler)(ctx, args.clone()).await;
        let error = outcome
            .as_ref()
            .err()
            .map(ToString::to_string)
            .unwrap_or_default();
        calibration::observe(name, &args, outcome.is_ok(), &error);
        let appendix = match (&self.hooks, hook_ctx) {
            (Some(hooks), Some(hook_ctx)) => {
                let reported = outcome.as_deref().map_err(|_| error.as_str());
                hooks
                    .after_call(&hook_ctx, name, &args, reported, notes)
                    .await
            }
            _ => None,
        };
        let output = match outcome {
            Ok(text) => ToolOutput::success(text),
            Err(_) => ToolOutput::failure(match calibration::hint(name, &args) {
                Some(hint) => format!("Error: {name} failed: {error}. {hint}"),
                None => format!("Error: {name} failed: {error}"),
            }),
        };
        match appendix {
            Some(appendix) => ToolOutput {
                text: output.text + &appendix,
                ..output
            },
            None => output,
        }
    }
}

/// Validate a JSON value against a schema; the error is the model-facing sentence (`Ok(())` if valid).
///
/// Tool-argument validation goes through the same path (`describe_violations`), and so does
/// the subagent's structured result — the wording is identical, so the model learns one dialect.
pub fn validate_value(schema: &Value, value: &Value) -> Result<(), String> {
    let validator = jsonschema::validator_for(schema)
        .map_err(|e| format!("this schema does not compile: {e}"))?;
    describe_violations(&validator, value)
}

/// Translate schema violations into one model-facing sentence: at most three, each with a field path.
///
/// No dumping the whole schema — it would flood the context, and the model only needs "what's wrong".
/// Returns `Ok(())` when everything is valid.
fn describe_violations(validator: &jsonschema::Validator, args: &Value) -> Result<(), String> {
    let all: Vec<String> = validator
        .iter_errors(args)
        .map(|error| {
            let path = error.instance_path();
            if path.is_empty() {
                format!("the arguments themselves: {error}")
            } else {
                format!("{path}: {error}")
            }
        })
        .collect();
    if all.is_empty() {
        return Ok(());
    }
    let shown = all.len().min(3);
    let mut text = all[..shown].join("；");
    if all.len() > shown {
        use std::fmt::Write as _;
        let _ = write!(text, "({} more)", all.len() - shown);
    }
    Err(text)
}

/// Take a required string argument. Clear errors for missing/wrong type — this text lands
/// in the model's context; reading it, it knows how to fix things.
pub fn require_str(args: &Value, key: &str) -> Result<String> {
    let value = args
        .get(key)
        .ok_or_else(|| anyhow::anyhow!("Missing parameter '{key}'"))?;
    let text = value
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("Parameter '{key}' should be a string, got {value}"))?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        anyhow::bail!("Parameter '{key}' must not be empty");
    }
    Ok(trimmed.to_string())
}

/// Take an optional integer argument (with a default).
pub fn opt_u32(args: &Value, key: &str, default: u32) -> Result<u32> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v.as_u64().map(|n| n as u32).ok_or_else(|| {
            anyhow::anyhow!("Parameter '{key}' should be a non-negative integer, got {v}")
        }),
    }
}
