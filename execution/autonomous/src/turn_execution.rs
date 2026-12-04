//! Shared workbench turn execution: one model loop and one prompt assembly for every host.
use crate::turn_prompt::{
    PromptParts, build_system, capability_note, load_soul, sent_stamp, thin_soul_for,
};
use jeeves_context::{budget_tokens, usage};
use jeeves_harness::driver::RoundOutput;
use jeeves_harness::{Reasoning, Round};
use jeeves_loop::{LoopEvent, LoopResult};
use jeeves_model::meter;
use jeeves_model::{Resolved, TextSink};
use jeeves_protocol::{
    ErrorObject, ServerNotification, TextDeltaNotification, ToolCompletedNotification,
    ToolDeltaNotification, ToolStartedNotification, ToolStatus, codes,
};
use jeeves_runtime::{
    task_host::narrow,
    turn_context::{PRELOOP_TIMEOUT, TurnFrame, interruptible, retrieve_memory},
    turn_history::{
        FORCED_RETRY_TURNS, HistoryStats, Loaded, SUMMARY_RESERVE_TOKENS, is_context_overflow,
        load_history,
    },
    turn_host::{BoxFuture, TurnHost},
};
use jeeves_tools::ToolRegistry;
use std::sync::Arc;

pub trait TurnExecutionHost: TurnHost {
    fn runtime(&self) -> &jeeves_runtime::runtime_engine::RuntimeEngine;
    fn pack_context(&self, message: &str) -> jeeves_config::profile::PackContext;
    fn restrict_pack_tools(&self, tools: ToolRegistry, message: &str) -> ToolRegistry;
    fn conversation_mode(&self) -> Result<&dyn jeeves_runtime::mode::ExecutionMode, ErrorObject>;
    fn evidence_only<'a>(
        &'a self,
        run_id: &'a str,
        home: &'a std::path::Path,
        tools: &'a ToolRegistry,
    ) -> BoxFuture<'a, Result<bool, ErrorObject>>;
    fn chat_pack(
        &self,
        home: &std::path::Path,
        message: &str,
    ) -> Option<Arc<dyn jeeves_verify::capability::ChatProcedure>>;
    fn research_scope(&self) -> Option<&dyn jeeves_verify::capability::EvidenceScopeService>;
    fn source_check(&self) -> Option<jeeves_verify::verify::SourceCheckFn>;
    fn completion_check(&self, _cwd: std::path::PathBuf) -> Option<jeeves_loop::CompletionCheck> {
        None
    }
    /// The lifecycle hooks the host installed, shared with its tool registry.
    fn hooks(&self) -> Option<Arc<jeeves_hooks::Hooks>> {
        None
    }
}

/// The output of one full loop.
pub struct FullTurn {
    pub result: LoopResult,
    pub verification: Option<Result<(), &'static str>>,
    pub history: HistoryStats,
}

impl RoundOutput for FullTurn {
    fn result(&self) -> &LoopResult {
        &self.result
    }
    fn research(&self) -> Option<Result<(), &'static str>> {
        self.verification
    }
}

pub async fn full_turn<H: TurnExecutionHost>(
    host: &H,
    resolved: &Resolved,
    message: &str,
    owner_request: Option<&str>,
    user_images: Vec<jeeves_model::ContentBlock>,
    frame: TurnFrame<'_>,
    inner: Option<jeeves_loop::Observer>,
) -> Result<FullTurn, ErrorObject> {
    let TurnFrame {
        session_id,
        turn_id,
        sink,
        interrupt,
        turn_cwd,
        resume,
        checkpoint,
        steering,
        ..
    } = frame.clone();
    let local_scope = frame.local_sources.is_some();
    let settings = host.settings();
    let run = host
        .runs()
        .for_turn(turn_id)
        .await
        .map_err(|error| ErrorObject {
            code: codes::INTERNAL_ERROR,
            message: format!("Cannot resolve task execution identity: {error}"),
            data: None,
        })?;
    let owner_run = run.as_ref().map(|r| r.id.as_str());
    let backups = host
        .binding_backups(owner_run, resolved)
        .await
        .map_err(|error| ErrorObject {
            code: codes::INTERNAL_ERROR,
            message: error.to_string(),
            data: None,
        })?;
    let execution = jeeves_model::model::with_fallback(
        host.catalog(),
        settings.max_tokens,
        resolved,
        backups,
        |model| {
            meter::metered(
                host.pool(),
                model,
                session_id,
                turn_id,
                owner_run,
                "execution",
            )
        },
    );
    let summary_model = meter::metered(
        host.pool(),
        resolved,
        session_id,
        turn_id,
        owner_run,
        "summary",
    );
    let quote_repair = frame
        .local_sources
        .as_ref()
        .filter(|sources| sources.verified_output().is_some())
        .map(|sources| {
            (
                sources,
                meter::metered(
                    host.pool(),
                    resolved,
                    session_id,
                    turn_id,
                    owner_run,
                    "quote_repair",
                ),
            )
        });
    let scoped_task = if let Some(run) = &run {
        jeeves_state::task_sources::get(host.pool(), &run.task_id)
            .await
            .map_err(|error| ErrorObject {
                code: codes::INTERNAL_ERROR,
                message: format!("Cannot resolve task origin: {error}"),
                data: None,
            })?
            .is_some()
    } else {
        false
    };
    if !local_scope && let Some((added, removed)) = host.mcp_refresh(&settings.home).await {
        eprintln!(
            "(jeeves) MCP tools rebuilt between turns: added [{}], removed [{}]",
            added.join(", "),
            removed.join(", ")
        );
    }
    let current_tools = host.current_tools(session_id);
    let evidence_only = match &run {
        Some(r) => {
            host.evidence_only(&r.id, &settings.home, &current_tools)
                .await?
        }
        None => false,
    };
    let channel_chat = turn_id.starts_with(jeeves_protocol::CHANNEL_TURN_PREFIX);
    let chat_pack =
        if run.is_none() && !channel_chat && !local_scope && host.is_main_session(session_id) {
            host.chat_pack(&settings.home, message)
        } else {
            None
        };
    let shared = channel_chat || scoped_task || evidence_only || local_scope || chat_pack.is_some();
    let (chat_operations, task_handoff, memory_context, dispatch) = tokio::join!(
        jeeves_runtime::turn_chat_operations::context(host, session_id),
        async {
            if evidence_only || local_scope {
                Ok(String::new())
            } else {
                jeeves_runtime::task_handoff::load(host, turn_id, session_id).await
            }
        },
        async {
            if shared {
                String::new()
            } else {
                retrieve_memory(host, message, &settings, &frame).await
            }
        },
        async {
            if shared {
                String::new()
            } else {
                host.dispatch_projection(session_id).await
            }
        },
    );
    let (chat_operations, task_handoff) = (chat_operations?, task_handoff?);

    let pack_context = host.pack_context(owner_request.unwrap_or(message));
    let skill_loader = if shared {
        jeeves_memory::skills::SkillLoader::new(Vec::new())
    } else {
        jeeves_memory::skills::SkillLoader::for_turn(&settings.home, &pack_context.skills)
    };
    let skill_hits = skill_loader.hits_capped(message, settings.skill_body_tokens.max(1) as usize);
    let mut skills = skill_hits.section;
    if !shared {
        for note in pack_context.knowledge {
            skills.push_str("\n\n");
            skills.push_str(&note);
        }
    }
    let skill_catalog = skill_loader.catalog(settings.skill_index_tokens.max(1) as usize);
    let prompt_message = if skill_hits.hints.is_empty() {
        skill_hits.message.clone()
    } else {
        format!("{}\n\n{}", skill_hits.hints.join("\n"), skill_hits.message)
    };
    let prompt_message = if resume.is_some() {
        prompt_message
    } else {
        format!("{}\n{prompt_message}", sent_stamp(chrono::Local::now()))
    };

    let memory_context = format!("{memory_context}{dispatch}{task_handoff}");

    let soul = if shared {
        "You are Jeeves. Reply to the current request in the originating chat.".into()
    } else if let Some(persona) = settings.behavior.as_ref().and_then(|p| p.persona.as_ref()) {
        persona.clone()
    } else {
        load_soul(
            &settings.home,
            thin_soul_for(&settings.soul_mode, &resolved.provider_id),
        )
    };
    let mut turn_tools = jeeves_runtime::tools::enabled_tools(&current_tools, &settings)
        .session_view_with(host.activation_set(session_id));
    if let Some(sources) = &frame.local_sources {
        turn_tools = sources.tools(&turn_tools).map_err(|error| ErrorObject {
            code: codes::INVALID_PARAMS,
            message: error.to_string(),
            data: None,
        })?;
    }
    if channel_chat {
        turn_tools = ToolRegistry::new();
    } else if scoped_task {
        for name in turn_tools
            .names()
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>()
        {
            if !matches!(
                name.as_str(),
                "read_file"
                    | "glob"
                    | "grep"
                    | "write_file"
                    | "edit"
                    | "apply_patch"
                    | "run_command"
                    | "todo_write"
            ) {
                turn_tools = turn_tools.without(&name);
            }
        }
    }
    let explicit_skill = !skill_hits.explicit_bodies.is_empty();
    jeeves_memory::tool::bind_explicit_skills(&mut turn_tools, skill_hits.explicit_bodies);
    let main_chat = host.is_main_session(session_id);
    let completion_check = if main_chat && !shared && owner_run.is_none() && resume.is_none() {
        turn_cwd.clone().and_then(|cwd| host.completion_check(cwd))
    } else {
        None
    };
    host.register_chat_tools(
        &mut turn_tools,
        turn_id,
        message,
        main_chat,
        channel_chat,
        frame.interaction_tool,
    );
    if chat_operations.unresolved || (main_chat && !local_scope && frame.interaction_tool.is_none())
    {
        turn_tools.restrict_to_reads(!chat_operations.unresolved);
    }
    if chat_operations.unresolved {
        eprintln!(
            "(jeeves) earlier chat operations need review; this loop permits only proven read tools"
        );
    }
    let memory_index = if shared {
        String::new()
    } else {
        jeeves_memory::mirror::recall_catalog(
            host.facts(),
            &jeeves_memory::bundle::Bundle::for_layer(&settings.home, settings.tenant_memory()),
        )
        .await
        .unwrap_or_else(|error| {
            eprintln!("(jeeves) memory catalog unavailable: {error}");
            String::new()
        })
    };

    let catalog_tools: &[&str] =
        if skill_catalog.has_readable_entry || !memory_index.is_empty() || explicit_skill {
            &[jeeves_memory::tool::READ_PAGE]
        } else {
            &[]
        };
    turn_tools = host.restrict_pack_tools(turn_tools, owner_request.unwrap_or(message));
    let discovery = turn_tools.configure_discovery(&settings.tool_policy, catalog_tools);
    let reserve = jeeves_model::tokens::estimate_text(&soul)
        + jeeves_model::tokens::estimate_text(&memory_context)
        + jeeves_model::tokens::estimate_text(&skills)
        + jeeves_model::tokens::estimate_tools(&turn_tools.schemas())
        + SUMMARY_RESERVE_TOKENS;
    let factor = host.chat().context_factor(session_id).await.unwrap_or(None);
    let history_budget = budget_tokens(resolved, &settings, factor).saturating_sub(reserve);

    let session_write_lock =
        jeeves_runtime::task_host::TaskHost::session_write_lock(host, session_id);
    let Loaded {
        messages: mut history,
        mut summary,
        stats: mut history_stats,
    } = if resume.is_some() || channel_chat || evidence_only || local_scope {
        Loaded::empty()
    } else {
        {
            let _compact_guard = session_write_lock.lock().await;
            let loaded = interruptible(
                interrupt.as_ref(),
                "compaction",
                tokio::time::timeout(
                    PRELOOP_TIMEOUT,
                    load_history(
                        host.chat(),
                        &summary_model,
                        session_id,
                        settings.history_turns,
                        history_budget,
                        None,
                    ),
                ),
            )
            .await;
            match loaded {
                Some(Ok(loaded)) => loaded,
                Some(Err(_)) => {
                    eprintln!(
                        "(jeeves) compaction took over {}s; this turn goes without history",
                        PRELOOP_TIMEOUT.as_secs()
                    );
                    Loaded::empty()
                }
                None => Loaded::empty(),
            }
        }
    };
    let instructions = if !evidence_only && !local_scope && chat_pack.is_none() {
        turn_cwd
            .as_deref()
            .and_then(jeeves_harness::agents_md::discover)
    } else {
        None
    };
    let tools_available = !turn_tools.schemas().is_empty();
    let capabilities = if local_scope {
        Some("Use only the authorized local sources and the current request. Refer to an authorized output by its relative filename.".into())
    } else if channel_chat {
        Some(if frame.interaction_tool.is_some() {
            "Hand off work within the originating chat and refer only to its tasks. For a request to execute a command, hand off the exact request.".into()
        } else {
            "Answer only the current message. The sender has no task dispatch permission.".into()
        })
    } else if scoped_task {
        Some("Work in this task's isolated directory. Report results for the chat that requested this work.".into())
    } else if main_chat && tools_available {
        let note = if frame.interaction_tool.is_some() && !chat_operations.unresolved {
            concat!(
                "Deliver the requested result here using the enabled tools and per-action approval; this includes multi-step work, outside sources and code changes. ",
                "Hand off the human's exact words only when the work must survive restarts, needs its own workspace, or needs checks kept on record. Continue identified tasks. ",
                "Scheduled or event-driven duties need owner review. A queued task inherits this session's permissions; report a send only on its receipt."
            )
        } else {
            "This main chat turn can use its read tools. Task handoff is unavailable for this turn."
        };
        Some(note.to_owned())
    } else {
        capability_note(&settings, tools_available)
    };
    let todo = if local_scope {
        None
    } else {
        host.todo_render(session_id)
    };
    let prompt_for = |summary: Option<&str>| {
        let mut prompt = build_system(PromptParts {
            soul: &soul,
            model: &resolved.model,
            provider: &resolved.provider_id,
            memory: &memory_context,
            memory_index: Some(memory_index.as_str()),
            skill_index: Some(skill_catalog.text.as_str()),
            skills: &skills,
            todo: todo.as_deref(),
            summary,
            instructions: instructions.as_deref(),
            capabilities: capabilities.as_deref(),
        });
        if !local_scope {
            prompt.tail.push_str(&chat_operations.prompt);
        }
        prompt.tail.push_str(&host.permission_note(session_id));
        prompt
    };
    let mut prompt = prompt_for(summary.as_deref());

    let usage = usage::usage_of(
        vec![
            ("soul", jeeves_model::tokens::estimate_text(&prompt.stable)),
            (
                "memory",
                jeeves_model::tokens::estimate_text(&memory_context)
                    + jeeves_model::tokens::estimate_text(&memory_index),
            ),
            (
                "skills",
                jeeves_model::tokens::estimate_text(&skill_catalog.text)
                    + jeeves_model::tokens::estimate_text(&skills),
            ),
            (
                "tools",
                jeeves_model::tokens::estimate_tools(&turn_tools.schemas()),
            ),
            ("history", jeeves_model::tokens::estimate_messages(&history)),
            (
                "summary",
                summary
                    .as_deref()
                    .map(jeeves_model::tokens::estimate_text)
                    .unwrap_or(0),
            ),
        ],
        budget_tokens(resolved, &settings, factor),
        settings.context_warn_ratio,
    );
    host.set_context_usage(session_id, usage);

    let delta_sink = sink.clone_box();
    let delta_turn_id = turn_id.to_string();
    let on_text: TextSink = Arc::new(move |delta: &str| {
        delta_sink.notification(ServerNotification::TextDelta(TextDeltaNotification {
            turn_id: delta_turn_id.clone(),
            delta: delta.to_string(),
        }));
    });

    let mut ctx = host.turn_tool_ctx(
        session_id,
        turn_cwd.clone(),
        host.session_approval(session_id, turn_id, sink),
    );
    ctx.delegation_tools = Some(Arc::new(
        turn_tools.names().into_iter().map(str::to_owned).collect(),
    ));
    ctx.turn_limits = frame.tool_limits.clone();
    ctx.worktree = if scoped_task {
        turn_cwd.clone()
    } else {
        frame.worktree.clone()
    };
    let limits = match &run {
        Some(run) => jeeves_runtime::contract::active_limits(
            host.pool(),
            &run.task_id,
            &run.id,
            resume.as_ref(),
        )
        .await
        .map_err(|message| ErrorObject {
            code: codes::INTERNAL_ERROR,
            message,
            data: None,
        })?,
        None => None,
    };
    ctx.task_run_id = run.map(|run| run.id);
    host.install_edit_checks(&mut ctx);
    ctx.activate = discovery;

    let tool_started: jeeves_loop::Observer = {
        let sink = sink.clone_box();
        let turn_id = turn_id.to_string();
        Arc::new(move |event| match event {
            LoopEvent::ToolStart {
                tool_use_id,
                name,
                args,
            } => {
                sink.notification(ServerNotification::ToolStarted(ToolStartedNotification {
                    turn_id: turn_id.clone(),
                    tool_use_id,
                    tool: name,
                    args,
                }));
            }
            LoopEvent::Tool {
                tool_use_id,
                name,
                output,
                success,
                duration_ms,
                ..
            } => {
                sink.notification(ServerNotification::ToolCompleted(
                    ToolCompletedNotification {
                        turn_id: turn_id.clone(),
                        tool_use_id,
                        tool: name,
                        output,
                        status: if success {
                            ToolStatus::Ok
                        } else {
                            ToolStatus::Error
                        },
                        duration_ms: Some(narrow(duration_ms)),
                    },
                ));
            }
            LoopEvent::ToolDelta { tool_use_id, chunk } => {
                sink.notification(ServerNotification::ToolDelta(ToolDeltaNotification {
                    turn_id: turn_id.clone(),
                    tool_use_id,
                    chunk,
                }));
            }
            _ => {}
        })
    };
    let observer: Option<jeeves_loop::Observer> = match inner {
        Some(inner) => {
            let combined: jeeves_loop::Observer = Arc::new(move |event| {
                tool_started(event.clone());
                inner(event);
            });
            Some(combined)
        }
        None => Some(tool_started),
    };

    let mut retried = false;
    let output_ceiling =
        host.catalog()
            .output_ceiling(&resolved.provider_id, &resolved.model, settings.max_tokens);
    let output = loop {
        let round = Round {
            task_store: Some(host.pool().clone()),
            system_prefix: Some(prompt.stable.clone()),
            system: prompt.tail.clone(),
            history: history.clone(),
            message: prompt_message.clone(),
            images: user_images.clone(),
            limits: limits.clone(),
            context_factor: factor,
            observer: observer.clone(),
            on_text: Some(on_text.clone()),
            interrupt: interrupt.clone(),
            checkpoint: checkpoint.clone(),
            steering: steering.clone(),
            resume: resume.clone(),
            completion_check: completion_check.clone(),
            hooks: host.hooks(),
        };
        let reasoning = Reasoning {
            delivery_request: owner_request.filter(|_| {
                main_chat
                    && !shared
                    && ctx.task_run_id.is_none()
                    && !local_scope
                    && chat_pack.is_none()
                    && resume.is_none()
            }),
            chat_pack: chat_pack.as_deref(),
            scope: host.research_scope(),
            local_quote_repair: quote_repair
                .as_ref()
                .map(|(sources, repair)| (*sources, repair)),
        };
        let attempt = host
            .runtime()
            .execute_turn(
                host.conversation_mode()?,
                jeeves_runtime::mode::Turn {
                    round,
                    model: &execution,
                    tools: &turn_tools,
                    context: ctx.clone(),
                    settings: &settings,
                    output_ceiling,
                    reasoning,
                },
            )
            .await;

        match attempt {
            Ok(result) => break result,
            Err(e) if !evidence_only && !local_scope && !retried && is_context_overflow(&e) => {
                eprintln!("(jeeves) context overflowed; compacting and retrying once");
                retried = true;
                let forced = {
                    let _compact_guard = session_write_lock.lock().await;
                    load_history(
                        host.chat(),
                        &summary_model,
                        session_id,
                        settings.history_turns,
                        0,
                        Some(FORCED_RETRY_TURNS),
                    )
                    .await
                };
                history = forced.messages;
                summary = forced.summary;
                history_stats = forced.stats;
                prompt = prompt_for(summary.as_deref());
            }
            Err(e) => {
                return Err(ErrorObject {
                    code: codes::PROVIDER_ERROR,
                    message: format!("Model call failed: {e}"),
                    data: None,
                });
            }
        }
    };

    Ok(FullTurn {
        result: output.result,
        verification: output.verification,
        history: history_stats,
    })
}

pub(crate) fn internal(error: impl std::fmt::Display) -> ErrorObject {
    ErrorObject {
        code: codes::INTERNAL_ERROR,
        message: error.to_string(),
        data: None,
    }
}
