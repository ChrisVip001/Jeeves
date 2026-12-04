use super::context::{EngineHandles, HostConfig, SessionControls};
use crate::{BuiltinTools, EventSink, Server, builtin_tools, memory_worker, models, resources};
use anyhow::{Context, Result};
use jeeves_config::Settings;
use jeeves_model::Resolved;
use jeeves_runtime::subagent::{Delegated, SubagentHost};
use jeeves_state::{Chat, Episodes, Facts};
use jeeves_tools::ToolRegistry;
use sqlx::sqlite::SqlitePool;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::Mutex as AsyncMutex;

pub(crate) const PACKS: &[&dyn jeeves_runtime::capability::Capability] = &[
    &jeeves_coding::Pack,
    &jeeves_computer_use::Pack,
    &jeeves_personal_ops::Pack,
    &jeeves_deep_research::Pack,
];
fn pack_catalog(home: &Path) -> Result<Arc<jeeves_config::profile::PackCatalog>> {
    Ok(Arc::new(jeeves_runtime::capability::catalog(home, PACKS)?))
}

struct RuntimeSubagentHost {
    packs: Arc<jeeves_config::profile::PackCatalog>,
    mcp: Arc<jeeves_mcp::live::McpLive>,
}

impl SubagentHost for RuntimeSubagentHost {
    fn child_tools(
        &self,
        tools: &ToolRegistry,
        home: &Path,
        settings: &Settings,
        readonly: bool,
        instruction: &str,
    ) -> ToolRegistry {
        let tools = crate::connector_settings::apply(home, &self.mcp.apply(tools));
        let mut child = jeeves_runtime::tools::enabled_tools(&tools, settings)
            .without(jeeves_tools::subagent::NAME)
            .without("todo_write");
        for name in self
            .packs
            .excluded_tools(settings.behavior.as_ref(), Some(instruction))
        {
            child.remove(&name);
        }
        if readonly { child.readonly() } else { child }
    }

    fn system_prompt(
        &self,
        home: &Path,
        settings: &Settings,
        resolved: &Resolved,
        tools_available: bool,
    ) -> (Option<String>, String) {
        let soul = settings
            .behavior
            .as_ref()
            .and_then(|p| p.persona.clone())
            .unwrap_or_else(|| {
                crate::turn::load_soul(
                    home,
                    crate::turn::thin_soul_for(&settings.soul_mode, &resolved.provider_id),
                )
            });
        let prompt = crate::turn::build_system(crate::turn::PromptParts {
            soul: &soul,
            model: &resolved.model,
            provider: &resolved.provider_id,
            memory: "",
            memory_index: None,
            skill_index: None,
            skills: "",
            todo: None,
            summary: None,
            instructions: None,
            capabilities: crate::turn::capability_note(settings, tools_available).as_deref(),
        });
        (Some(prompt.stable), prompt.tail)
    }
}

impl Server {
    /// Start the background memory worker on this server (idempotent).
    ///
    /// **The process owns the worker, not the library**: the CLI (REPL and the stdio
    /// daemon) calls this; `open()` does not, so the eval harness and assembly tests stay
    /// deterministic (a background model call must never race an assertion). Without a
    /// worker, `finalize_turn` does the same memory work inline — one function, two callers.
    pub fn attach_memory_worker(&mut self) {
        if self.host.memory_worker.is_some() {
            return;
        }
        let worker = memory_worker::MemoryWorker::spawn(memory_worker::Deps {
            chat: self.engine.chat.clone(),
            facts: self.engine.facts.clone(),
            episodes: self.engine.episodes.clone(),
            settings: self.host.settings.shared(),
            resolved: self.host.resolved.clone(),
            meter: memory_worker::runtime_meter(self.engine.pool.clone()),
            owner: self
                .host
                ._execution_owner
                .clone()
                .map(|owner| owner as Arc<dyn Send + Sync>),
        });
        self.host.memory_worker = Some(worker);
    }

    /// Stop the worker, waiting briefly for a run in flight. Called on orderly shutdown.
    pub async fn stop_memory_worker(&self) {
        if let Some(worker) = self.host.memory_worker.as_ref() {
            worker.stop().await;
        }
    }

    /// Isolated embedding: the caller must exclusively own the supplied store.
    /// Production entry points use `open` to acquire ownership before recovery.
    pub async fn boot(pool: SqlitePool, settings: Settings) -> Self {
        Self::boot_owned(
            pool,
            pack_catalog(&settings.home).expect("valid embedding capability catalog"),
            settings,
            None,
            |_| {},
        )
        .await
    }

    /// Configure test doubles before recovered workers clone the server.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn boot_fixture(
        pool: SqlitePool,
        settings: Settings,
        configure: impl FnOnce(&mut Self),
    ) -> Self {
        Self::boot_owned(
            pool,
            pack_catalog(&settings.home).expect("valid embedding capability catalog"),
            settings,
            None,
            configure,
        )
        .await
    }

    async fn boot_owned(
        pool: SqlitePool,
        packs: Arc<jeeves_config::profile::PackCatalog>,
        mut settings: Settings,
        execution_owner: Option<Arc<jeeves_state::lock::DaemonLock>>,
        configure: impl FnOnce(&mut Self),
    ) -> Self {
        if let Err(error) = jeeves_state::db::interrupt_in_flight_requests(&pool).await {
            eprintln!("(jeeves) interrupted model requests could not be closed: {error}");
        }
        let secrets = models::new_secrets();
        if let Err(error) = crate::hosts::browser::downloads::recover(&pool, &settings.home).await {
            eprintln!("(jeeves) browser artifact recovery failed: {error}");
        }
        let boot_settings = settings.clone();
        let file = match jeeves_config::models::read_models(&settings.home) {
            Ok(mut file) => {
                if let Err(e) = jeeves_config::models::recover_change(
                    &settings.home,
                    &mut file,
                    &mut secrets.lock().expect("secrets lock"),
                ) {
                    eprintln!("(jeeves) model change recovery pending: {e}");
                }
                file
            }
            Err(e) => {
                eprintln!("(jeeves) model profiles unavailable: {e}");
                Default::default()
            }
        };
        jeeves_config::models::apply_active(
            &file,
            &boot_settings.home,
            &mut *secrets.lock().expect("secrets lock"),
            &mut settings,
        );
        let models = models::new_models(file);
        let routes_boot = jeeves_config::routes::load_routes(&settings.home);
        if routes_boot.mode == jeeves_config::routes::RouteMode::Auto {
            eprintln!(
                "(jeeves) model routing: auto ({} profiles, {} tier mappings)",
                jeeves_config::routes::routes_path(&settings.home).display(),
                routes_boot.routes.len()
            );
        }
        let route_cache = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
        let capacity_changed = tokio::sync::watch::channel(()).0;
        let settings = super::settings_store::SettingsStore::new(
            settings,
            boot_settings,
            capacity_changed.clone(),
        );
        let snapshot = settings.snapshot();
        let catalog = Arc::new(jeeves_model::catalog::Catalog::load(&snapshot.home));
        let model_settings = snapshot.clone();
        let model_catalog = catalog.clone();
        let model_setup =
            tokio::task::spawn_blocking(move || {
                match jeeves_model::resolve_at_startup(&model_settings, &model_catalog) {
                    Ok(resolved) => Some(resolved),
                    Err(reason) => {
                        eprintln!(
                            "(jeeves) no model configured yet, turn/* unavailable — {reason}"
                        );
                        None
                    }
                }
            });
        jeeves_memory::skills::seed_default_skills(&snapshot.home);
        {
            let loader = jeeves_memory::skills::SkillLoader::for_home(&snapshot.home);
            for (skill, missing) in loader.dangling_dependencies() {
                eprintln!(
                    "(jeeves) skill '{skill}' depends on '{missing}', which is missing; it takes no part in implicit triggering"
                );
            }
        }
        if std::fs::read_dir(snapshot.home.join("tools"))
            .map(|dir| {
                dir.flatten()
                    .any(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
            })
            .unwrap_or(false)
        {
            eprintln!(
                "(jeeves) {} holds tool definitions, but custom tools (`define_tool`) were removed — turn each into a skill that runs the command with `run_command`",
                snapshot.home.join("tools").display()
            );
        }

        let notifier = jeeves_tools::notify::load(&snapshot.home, snapshot.notify_enabled);
        let approval_log = jeeves_state::Approvals::new(pool.clone());
        let grants = jeeves_state::Grants::new(pool.clone());
        let restored_approvals = match grants.pending_restore(chrono::Utc::now().timestamp()).await
        {
            Ok(rows) => {
                if !rows.is_empty() {
                    eprintln!(
                        "(jeeves) {} approval question(s) outlived the restart and wait for an answer",
                        rows.len()
                    );
                }
                rows
            }
            Err(error) => {
                eprintln!("(jeeves) pending approvals could not be restored: {error}");
                Vec::new()
            }
        };
        let mut boot = snapshot.clone();
        boot.exec_enabled = true;
        boot.write_enabled = true;
        boot.delegate_enabled = true;
        let builtin = builtin_tools(
            &boot,
            pool.clone(),
            notifier.clone(),
            execution_owner.clone(),
        )
        .await;
        let boot_home = snapshot.home.clone();
        let BuiltinTools {
            browser,
            mut tools,
            jobs: jobs_handle,
            exec_allow,
            exec_session_allow,
            write_approved_dirs,
            mcp,
        } = builtin;
        let mcp = Arc::new(jeeves_mcp::live::McpLive::new(mcp, &boot_home, &mut tools));
        let permissions = crate::permissions::load(pool.clone()).await;
        tools.set_execution_policy(permissions.clone());
        let hooks = Arc::new(jeeves_hooks::Hooks::watch(&boot_home));
        tools.set_hooks(hooks.clone());
        tools.set_resources(Arc::new(resources::Mutations::default()));
        let facts = Facts::new(pool.clone());
        let episodes = Episodes::new(pool.clone());
        let chat = Chat::new(pool.clone());
        match chat.recover_consolidation_claims().await {
            Ok(count) if count > 0 => eprintln!(
                "(jeeves) recovered {count} unfinished memory source rows; extraction will retry without replaying task tools"
            ),
            Ok(_) => {}
            Err(error) => eprintln!(
                "(jeeves) memory claim recovery failed; claims retained for the next startup: {error}"
            ),
        }
        let ledger = jeeves_state::Ledger::new(pool.clone());
        if let Ok(0) = ledger.count().await {
            match jeeves_state::ledger::backfill_from_chat(&pool).await {
                Ok(report) if report.turns > 0 => eprintln!(
                    "(jeeves) first start: backfilling {} turns from {} sessions into the ledger (marked folded — the tool output of those turns survives only as a summary)",
                    report.sessions, report.turns
                ),
                Ok(_) => {}
                Err(e) => eprintln!(
                    "(jeeves) ledger backfill failed (not blocking startup; run `jeeves memory backfill` later): {e}"
                ),
            }
        }
        let usage = jeeves_state::Usage::new(pool.clone());
        let checkpoints = jeeves_state::Checkpoints::new(pool.clone());

        let resolved = Arc::new(RwLock::new(
            model_setup.await.expect("model setup panicked"),
        ));
        let todo = Arc::new(jeeves_tools::todo::TodoBoard::new());
        tools.register(jeeves_tools::todo::todo_write(todo.clone()));

        {
            tools.register_exclusive(jeeves_tools::subagent::delegate_task(Arc::new(Delegated {
                tools: Arc::new(tools.clone()),
                host: Arc::new(RuntimeSubagentHost {
                    mcp: mcp.clone(),
                    packs: packs.clone(),
                }),
                facts: facts.clone(),
                episodes: episodes.clone(),
                chat: chat.clone(),
                settings: settings.shared(),
                resolved: resolved.clone(),
                catalog: catalog.clone(),
                hooks: Some(hooks.clone()),
            })));
        }

        let approvals = super::approvals::ApprovalDesk::new(grants.clone(), restored_approvals);
        let push = Arc::new(crate::hosts::approval_push::PushHost::new(
            pool.clone(),
            settings.boot().home.clone(),
            settings.boot().web_push_contact.clone(),
            secrets.clone(),
            crate::hosts::live_approvals(approvals.live_table()),
        ));
        let mut server = Self {
            engine: EngineHandles {
                runtime: Arc::new(jeeves_runtime::runtime_engine::RuntimeEngine::from_store(
                    pool.clone(),
                    execution_owner.clone(),
                    settings.boot().approval_timeout_secs,
                )),
                facts,
                episodes,
                chat,
                ledger,
                usage,
                checkpoints,
                approval_log,
                queue: jeeves_state::Queue::new(pool.clone()),
                tasks: jeeves_state::Tasks::new(pool.clone()),
                completions: Arc::new(jeeves_state::completions::Completions::new(pool.clone())),
                completion_lock: Arc::new(AsyncMutex::new(())),
                runs: jeeves_state::Runs::new(pool.clone()),
                steps: jeeves_state::Steps::new(pool.clone()),
                events: jeeves_state::Events::new(pool.clone()),
                artifacts: jeeves_state::Artifacts::new(pool.clone()),
                pool,
                grants,
            },
            sessions: SessionControls {
                turns: super::turns::TurnRegistry::new(capacity_changed.clone()),
                approvals,
                push,
                todo,
                session_locks: Arc::new(Mutex::new(HashMap::new())),
                context_usage: Arc::new(Mutex::new(HashMap::new())),
                activations: Arc::new(Mutex::new(HashMap::new())),
                drain_epoch: Arc::new(std::sync::atomic::AtomicI32::new(0)),
                draining: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            },
            host: HostConfig {
                packs,
                acceptance_peer: crate::acceptance_peer::connect().await,
                browser,
                permissions,
                memory_worker: None,
                notifier,
                settings,
                resolved,
                tools: Arc::new(tools),
                hooks,
                exec_allow,
                exec_session_allow,
                write_approved_dirs,
                mcp,
                jobs: jobs_handle,
                models,
                route_cache,
                catalog,
                secrets,
                _execution_owner: execution_owner,
                capabilities: Default::default(),
                extension: Arc::new(crate::extension::NoopAssistant),
            },
        };
        configure(&mut server);
        if server
            .settings()
            .behavior
            .as_ref()
            .is_none_or(|p| p.recovery)
        {
            let settled = server
                .host
                .extension
                .recover_on_boot(&server.engine.pool)
                .await;
            if !settled.is_empty() {
                server.sessions.approvals.forget_restored(&settled);
            }
            server.restore_tasks().await;
        }
        server.host.extension.start_completion_delivery(&server);
        server
    }

    /// Flush already committed production receipts; this grants no execution capability.
    pub async fn flush_completion_notices(&self) {
        self.host.extension.flush_completions(self).await;
    }

    /// Boot restore for long tasks (migrations 0014 + 0017), in dependency order:
    ///
    /// 1. a step left `running` means "sent, its result never landed". It becomes `waiting` —
    ///    **never replayed**: a write that may already have happened is a human's call;
    /// 2. a run left `running` belonged to the dead process: closed as `waiting` too;
    /// 3. a `running` task row is marked suspended with the honest reason (the turn's `open`
    ///    checkpoint may then flip it back to running).
    ///
    /// There is no goal to restore any more: a goal is a column on the row, so step 3 already
    /// brings it back with everything else.
    pub async fn restore_tasks(&self) {
        if self.host.jobs.is_none() {
            match jeeves_state::Jobs::new(self.engine.pool.clone())
                .reconcile_interrupted()
                .await
            {
                Ok(jobs) => {
                    for job in jobs {
                        eprintln!(
                            "(jeeves) job {} interrupted at restart; execution host is disabled",
                            job.id
                        );
                    }
                }
                Err(e) => eprintln!("(jeeves) disabled job host reconciliation failed: {e}"),
            }
        }

        match self
            .engine.steps
            .settle_running("the process exited before this step was recorded, so the outcome is unknown — confirm whether to redo it")
            .await
        {
            Ok(0) => {}
            Ok(count) => eprintln!(
                "(jeeves) reconcile: {count} step(s) were interrupted before their result was recorded; marked waiting (not replayed — waiting on you)"
            ),
            Err(e) => eprintln!("(jeeves) step reconciliation could not read the database (not blocking startup): {e}"),
        }
        match self.engine.runs.open_runs().await {
            Ok(runs) => {
                for run in runs {
                    match self.engine.runs.close(&run.id, jeeves_state::RunStatus::Waiting,
                        Some("the process restarted before this run finished; waiting for confirmation")).await {
                        Ok(()) => eprintln!("(jeeves) reconcile: run {} (task {}) marked waiting after restart", run.id, run.task_id),
                        Err(error) => eprintln!("(jeeves) reconcile: could not mark run {} waiting: {error}", run.id),
                    }
                }
            }
            Err(e) => eprintln!(
                "(jeeves) run-ledger reconciliation could not read the database (not blocking startup): {e}"
            ),
        }
        match self.engine.tasks.reconcile_restart().await {
            Ok(rows) if !rows.is_empty() => {
                for row in &rows {
                    eprintln!(
                        "(jeeves) reconcile: task \"{}\" was still running when the process exited; marked suspended (session {})",
                        row.title,
                        row.session_id.as_deref().unwrap_or("(no session)")
                    );
                }
            }
            Ok(_) => {}
            Err(e) => eprintln!(
                "(jeeves) task reconciliation could not read the database (not blocking startup): {e}"
            ),
        }
        let dispatch = jeeves_state::dispatch::TaskDispatch::new(self.engine.pool.clone());
        match dispatch.reconcile().await {
            Ok(ids) => {
                for id in ids {
                    eprintln!(
                        "(jeeves) task {id}: dispatch interrupted before checkpoint; needs review"
                    );
                }
            }
            Err(e) => eprintln!("(jeeves) task dispatch reconciliation failed: {e}"),
        }
        match self.engine.queue.reconcile_interrupted().await {
            Ok(rows) => {
                for row in rows {
                    let note = "(this queued instruction was interrupted; its outcome is unknown. Review the transcript and confirm before retrying.)";
                    eprintln!(
                        "(jeeves) queued instruction {} in session {} needs attention after restart",
                        row.id, row.session_id
                    );
                    if let Err(e) = self
                        .engine
                        .chat
                        .append_exchange_for(
                            &row.message,
                            note,
                            &row.session_id,
                            "app-server",
                            None,
                            None,
                        )
                        .await
                    {
                        eprintln!("(jeeves) interrupted queue notice could not be recorded: {e}");
                    }
                }
            }
            Err(e) => eprintln!("(jeeves) queued instruction reconciliation failed: {e}"),
        }
        match jeeves_state::waits::JobWaits::new(self.engine.pool.clone())
            .pending()
            .await
        {
            Ok(waits) => {
                let (sink, receiver) = EventSink::channel();
                drop(receiver);
                for wait in waits {
                    eprintln!(
                        "(jeeves) restored background-job wait for task {}",
                        wait.task_id
                    );
                    crate::task::waits::arm(
                        self.clone(),
                        Box::new(sink.clone()),
                        crate::wake::Wake::Jobs(wait),
                    );
                }
            }
            Err(e) => eprintln!("(jeeves) durable job waits could not be restored: {e}"),
        }
        match jeeves_state::external_waits::ExternalWaits::new(self.engine.pool.clone())
            .pending()
            .await
        {
            Ok(waits) => {
                let (sink, receiver) = EventSink::channel();
                drop(receiver);
                for wait in waits {
                    eprintln!(
                        "(jeeves) restored external-input wait for task {}",
                        wait.task_id
                    );
                    crate::task::waits::arm(
                        self.clone(),
                        Box::new(sink.clone()),
                        crate::wake::Wake::Input(wait),
                    );
                }
            }
            Err(error) => eprintln!("(jeeves) external-input waits could not be restored: {error}"),
        }
        match self.engine.queue.sessions_with_pending().await {
            Ok(sessions) => {
                for session in sessions {
                    eprintln!(
                        "(jeeves) reconcile: session {session} still has queued messages; it carries on"
                    );
                    let server = self.clone();
                    tokio::spawn(async move { crate::turn::drain_queue(&server, &session).await });
                }
            }
            Err(e) => {
                eprintln!("(jeeves) queued messages could not be read (not blocking startup): {e}")
            }
        }
    }
}

/// Open state.db under `settings.home` and assemble.
pub async fn open(settings: &Settings) -> Result<Server> {
    open_with(settings, |_| {}).await
}

/// Open state.db under `settings.home` and assemble with a host customizer.
pub async fn open_with(settings: &Settings, configure: impl FnOnce(&mut Server)) -> Result<Server> {
    let settings = settings.clone().with_saved_patch().with_context(|| {
        format!(
            "could not read {}",
            jeeves_config::patch_path(&settings.home).display()
        )
    })?;

    if let Err(why) = settings.validate() {
        anyhow::bail!(
            "The configuration has a problem, so Jeeves will not start: {why}\n( fix that variable, or drop the override in <home>/settings.json; the boundary table is in jeeves-config's BOUNDS and docs/configuration.md)"
        );
    }

    if let Err(why) = jeeves_hooks::Hooks::load(&settings.home) {
        anyhow::bail!(
            "The lifecycle hooks file has a problem, so Jeeves will not start: {why}\n(fix or remove it; the format is in docs/configuration.md, section Lifecycle hooks)"
        );
    }

    let packs = pack_catalog(&settings.home)?;
    if let Some(b) = &settings.behavior {
        packs.validate(b)?;
        let loaded = jeeves_config::profile::LoadedProfile::personal(&settings.home)?;
        let manifest = loaded.manifest(jeeves_personal_ops::MANIFEST)?;
        for effect in b.effects.keys().filter(|id| {
            loaded
                .permission
                .external_effects
                .as_ref()
                .is_none_or(|allowed| allowed.contains(*id))
        }) {
            let source = loaded.graph(
                "personal-ops",
                &manifest,
                effect,
                jeeves_personal_ops::workflow,
            )?;
            let graph: jeeves_kernel::graph::Graph = serde_json::from_str(&source)?;
            let key = if effect == jeeves_personal_ops::document::DELIVER {
                "document"
            } else {
                "envelope"
            };
            graph.validate(
                jeeves_kernel::domain::StrategyKind::Hybrid,
                &std::collections::BTreeMap::from([(key.into(), serde_json::Value::Null)]),
            )?;
        }
    }
    settings.ensure_home()?;
    let ownership =
        Arc::new(jeeves_state::lock::acquire(&settings.home).map_err(anyhow::Error::msg)?);
    let pool =
        jeeves_state::db::open_layer(&settings.home.join("state.db"), settings.tenant_memory())
            .await?;
    Ok(Server::boot_owned(pool, packs, settings, Some(ownership), configure).await)
}
