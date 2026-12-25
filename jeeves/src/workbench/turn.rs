//! One user turn, from admission to a saved transcript.
use super::*;
use jeeves_kernel::Status;

pub(super) struct EventModel {
    client: Client,
    window: jeeves_kernel::context::Window,
    events: EventSink,
    host: GeneralHost,
    session: String,
    images: Vec<String>,
    before: Option<Arc<tokio::sync::Notify>>,
    budget: Option<usage::Budget>,
    meter: Meter,
}

impl Model for EventModel {
    type State = Value;
    type Error = ModelError;

    fn take_input(&mut self) -> Option<Value> {
        let text = self.host.take_queued(&self.session).join("\n");
        let text = text.trim().to_owned();
        if text.is_empty() {
            return None;
        }
        self.events.emit(GeneralEvent::User { text: text.clone() });
        Some(json!({"role": "user", "content": text}))
    }

    async fn complete(&mut self, req: Request<'_, Value>) -> Result<Reply<Value>, ModelError> {
        let view = self.window.view(req.history);
        let mut result = self.send(&req, &view).await;
        if matches!(result, Err(ModelError::ContextLimit))
            && let Some(smaller) = self.window.on_overflow(req.history)
        {
            self.events.emit(GeneralEvent::StreamReset);
            result = self.send(&req, &smaller).await;
        }
        // Wait before the kernel admits a reply. Cancellation here leaves no
        // outstanding tool group, intent record, or writable hook to recover.
        if let Some(before) = self.before.take() {
            before.notified().await;
        }
        result
    }
}

impl EventModel {
    async fn send(
        &mut self,
        request: &Request<'_, Value>,
        history: &[jeeves_kernel::Exchange<Value>],
    ) -> Result<Reply<Value>, ModelError> {
        let events = self.events.clone();
        let req = Request {
            prompt: request.prompt,
            history,
            action: request.action,
            images: &self.images,
        };
        let budget = self.budget.clone();
        let meter = self.meter.clone();
        self.client
            .complete_streaming_if(
                req,
                move |_bytes| budget.as_ref().is_none_or(|budget| budget.allows(&meter)),
                move |delta| match delta {
                    Delta::Text(delta) => events.emit(GeneralEvent::TextDelta { delta }),
                    Delta::Reasoning(delta) => events.emit(GeneralEvent::ReasoningDelta { delta }),
                },
                || self.events.emit(GeneralEvent::StreamReset),
            )
            .await
    }
}

// Keep the display transcript independent of the transport. Command outputs
// and provisional model text are committed once, at their respective boundaries.
fn record(entries: &mut Vec<TranscriptEntry>, event: &GeneralEvent) {
    match event {
        GeneralEvent::User { text } => entries.push(TranscriptEntry::User { text: text.clone() }),
        GeneralEvent::StreamReset => {
            if matches!(entries.last(), Some(TranscriptEntry::Assistant { .. })) {
                entries.pop();
            }
        }
        GeneralEvent::TextDelta { delta } => {
            if let Some(TranscriptEntry::Assistant { text }) = entries.last_mut() {
                text.push_str(delta);
            } else {
                entries.push(TranscriptEntry::Assistant {
                    text: delta.clone(),
                });
            }
        }
        GeneralEvent::ToolStart { id, command } => entries.push(TranscriptEntry::Tool {
            id: id.clone(),
            command: command.clone(),
            status: "unconfirmed".into(),
            output: String::new(),
        }),
        GeneralEvent::ToolEnd {
            id,
            ok,
            status,
            output,
        } => {
            let status = if *ok {
                status.clone()
            } else {
                format!("failed ({status})")
            };
            if let Some(TranscriptEntry::Tool {
                id: active,
                status: result,
                output: text,
                ..
            }) = entries.last_mut()
                && active == id
            {
                *result = status;
                text.clone_from(output);
            } else {
                entries.push(TranscriptEntry::Tool {
                    id: id.clone(),
                    command: String::new(),
                    status,
                    output: output.clone(),
                });
            }
        }
        GeneralEvent::ReasoningDelta { .. }
        | GeneralEvent::ToolOutput { .. }
        | GeneralEvent::Error { .. }
        | GeneralEvent::TurnDone { .. } => {}
    }
}

// The kernel drives the whole group. The environment journals individual
// effects and stops between calls when interrupted.
async fn drive(
    agent: &mut Agent<EventModel, GeneralEnv>,
    interrupt: &Interrupt,
) -> Result<Status, jeeves_kernel::Error<ModelError>> {
    tokio::select! {
        biased;
        _ = interrupt.wait() => Ok(agent.cancel()),
        result = agent.run_until(|| interrupt.fired()) => result,
    }
}

fn status(
    result: Result<Status, jeeves_kernel::Error<ModelError>>,
) -> Result<&'static str, String> {
    match result {
        Ok(Status::Answered) => Ok("completed"),
        Ok(Status::NoText) => Ok("no_text"),
        Ok(Status::Cancelled) => Ok("cancelled"),
        Ok(Status::Waiting) => Err(recovery::REVIEW.into()),
        Ok(Status::Ready) => Err("unfinished decision".into()),
        Err(error) => Err(match error {
            jeeves_kernel::Error::Model(error) => model_error_text(error),
            jeeves_kernel::Error::InvalidInput => "invalid model input".into(),
            jeeves_kernel::Error::InvalidCall => "model made an invalid tool call".into(),
            jeeves_kernel::Error::EmptyReply => "model returned an empty reply".into(),
            jeeves_kernel::Error::InvalidResults => "tool results did not match the call".into(),
            jeeves_kernel::Error::NotWaiting => "session state was not waiting".into(),
        }),
    }
}

impl GeneralHost {
    pub(super) fn remember_session_approval(&self, id: &str, scope: &str, key: String) {
        let Ok(mut approvals) = self.inner.approvals.lock() else {
            return;
        };
        let entry = approvals
            .entry(id.to_owned())
            .or_insert_with(|| SessionApprovals {
                scope: scope.to_owned(),
                keys: BTreeSet::new(),
            });
        if entry.scope != scope {
            entry.scope = scope.to_owned();
            entry.keys.clear();
        }
        if entry.keys.len() < 64 {
            entry.keys.insert(key);
        }
    }

    pub(super) fn session_approvals(&self, id: &str, scope: &str) -> BTreeSet<String> {
        self.inner
            .approvals
            .lock()
            .ok()
            .and_then(|approvals| {
                approvals
                    .get(id)
                    .filter(|entry| entry.scope == scope)
                    .map(|entry| entry.keys.clone())
            })
            .unwrap_or_default()
    }

    pub(crate) fn claim_turn(&self, id: &str) -> Result<BusyGuard, String> {
        let mut busy = self
            .inner
            .busy
            .lock()
            .map_err(|_| "session lock poisoned")?;
        if busy.contains_key(id) {
            return Err("This session is already running.".into());
        }
        let interrupt = Arc::new(Interrupt::default());
        let turn_id = format!(
            "turn-{}-{}",
            now_ms(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed) + 1
        );
        busy.insert(id.to_owned(), interrupt.clone());
        if let Ok(mut active) = self.inner.active_turns.lock() {
            active.insert(id.to_owned(), turn_id.clone());
        }
        Ok(BusyGuard {
            host: self.clone(),
            id: id.to_owned(),
            turn_id,
            interrupt,
        })
    }

    pub fn active_turn_id(&self, id: &str) -> Option<String> {
        self.inner
            .active_turns
            .lock()
            .ok()
            .and_then(|active| active.get(id).cloned())
    }

    pub async fn send_message(
        &self,
        id: &str,
        text: &str,
        emit: Arc<dyn Fn(GeneralEvent) + Send + Sync>,
    ) -> Result<GeneralTurn, String> {
        self.send_message_with_images(id, text, Vec::new(), emit)
            .await
    }

    pub async fn send_message_with_images(
        &self,
        id: &str,
        text: &str,
        images: Vec<String>,
        emit: Arc<dyn Fn(GeneralEvent) + Send + Sync>,
    ) -> Result<GeneralTurn, String> {
        let (turn, error) = self.send_message_report(id, text, images, emit).await?;
        error.map_or(Ok(turn), Err)
    }

    /// Include evidence from this exact turn when inference failed after a
    /// command. Admission and persistence errors have no committed report.
    pub async fn send_message_report(
        &self,
        id: &str,
        text: &str,
        images: Vec<String>,
        emit: Arc<dyn Fn(GeneralEvent) + Send + Sync>,
    ) -> Result<(GeneralTurn, Option<String>), String> {
        let claim = self.claim_turn(id)?;
        self.send_claimed_message_report(&claim, text, images, None, emit)
            .await
    }

    pub async fn resume_decision(
        &self,
        id: &str,
        reply: DecisionReply,
        emit: Arc<dyn Fn(GeneralEvent) + Send + Sync>,
    ) -> Result<GeneralTurn, String> {
        self.claim_turn(id)?.resume_decision(reply, emit).await
    }

    async fn send_claimed_message_report(
        &self,
        claim: &BusyGuard,
        text: &str,
        images: Vec<String>,
        reply: Option<&DecisionReply>,
        emit: Arc<dyn Fn(GeneralEvent) + Send + Sync>,
    ) -> Result<(GeneralTurn, Option<String>), String> {
        let id = claim.id.as_str();
        let interrupt = &claim.interrupt;
        let text = text.trim();
        let images = normalize_images(images)?;
        if text.is_empty() && images.is_empty() {
            return Err("message is empty".to_owned());
        }
        let events = EventSink::new(emit.clone());
        let slot = self.slot(id).await?;
        let turn_started = std::time::Instant::now();
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        if let Some(r) = reply {
            if r.declined() {
                return Err("Use decline_decision.".into());
            }
            guard.check_reply(r)?;
        } else {
            guard.ensure_settled()?;
        }
        let mut session_config = guard.stored.config.clone().unwrap_or_else(|| self.config());
        if self.reconcile_model(&mut session_config) {
            guard.stored.meta.model = session_config.model.clone();
            guard.stored.config = Some(session_config.clone());
        }
        let config = apply_gateway_route(&session_config);
        let cwd = PathBuf::from(&guard.stored.meta.cwd);
        if !cwd.is_dir() {
            return Err(format!("workspace {} is not available", cwd.display()));
        }
        let shell = guard.stored.meta.shell;
        self.validate_shell(shell, &cwd)?;
        let (key, extra_headers, auth_base) = self.resolve_credentials(&config).await?;
        let base = auth_base.or_else(|| config.api_base.clone());
        if config.provider == ProviderKind::Chat
            && base.as_deref().is_none_or(|value| value.trim().is_empty())
        {
            return Err("openai-chat needs --api-base (or api_base in config.json)".to_owned());
        }
        let reasoning = self.reasoning(&config, &config.reasoning)?;
        let mut location = Snapshots::location(&self.inner.general_dir.join("snapshots"), &cwd)
            .map_err(|e| e.to_string())?;
        let workspace = Arc::new(location.turn_guard().map_err(|e| e.to_string())?);
        let start = guard.stored.meta.clone();
        let meter = Meter::default();
        let limits = config.limits();
        let summary_attempted = reply.is_none()
            && guard.stored.state.is_some()
            && limits.needs_summary(guard.stored.last_input, text);
        if summary_attempted {
            // Preemptive compaction is optional. Its requests still count.
            let _ = self.compact_stored(&mut guard.stored, &config).await;
        }

        // Missing Git disables file checkpoints, never workspace ownership.
        let snapshots = match location.initialize() {
            Ok(()) => Some(Arc::new(location)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(format!("Could not initialize workspace snapshot: {error}")),
        };
        let mut checkpoint = guard.stored.checkpoint(None, text);

        let hooks = self.session_hooks(shell);
        let approval_scope = guard.stored.approval_scope(&hooks)?;
        let approved = reply.is_some_and(|r| {
            matches!(
                r.action,
                decision::Action::Approve | decision::Action::ApproveSession
            )
        });
        if let Some(r) = reply {
            guard
                .stored
                .validate_release(r, &hooks, snapshots.as_deref())?;
            if r.action == decision::Action::ApproveSession
                && let Some(key) = guard
                    .stored
                    .decision
                    .as_ref()
                    .and_then(Decision::session_key)
            {
                self.remember_session_approval(id, &approval_scope, key);
            }
        }
        let approved_keys = self.session_approvals(id, &approval_scope);

        let transcript = Arc::new(Mutex::new(Vec::new()));
        let recorded = transcript.clone();
        let record_sink = EventSink::new(Arc::new(move |event| {
            record(
                &mut recorded.lock().unwrap_or_else(|e| e.into_inner()),
                &event,
            );
            emit(event);
        }));
        if reply.is_none() {
            record_sink.emit(GeneralEvent::User {
                text: text.to_owned(),
            });
        }

        let is_follow_up = guard.stored.state.is_some();
        let outputs = self
            .inner
            .general_dir
            .join("sessions")
            .join(&guard.stored.meta.id)
            .join("outputs");
        let mut prompt = guard.stored.prompt.clone();
        let attempt_state = guard.stored.state.as_ref();
        let prefix = attempt_state.map_or(0, |s| s.history().len());
        let (result, answer, new_state, outcomes, awaiting) = {
            let instructions =
                self.turn_instructions(&cwd, shell, self.settings().progress_updates);
            let client =
                build_general_client(&config, &key, &extra_headers, base.as_deref(), reasoning)?
                    .with_instruction_sections(
                        instructions.contract,
                        instructions.workspace,
                        instructions.communication,
                    )
                    .with_prompt_cache_session(id);
            let attempt_images = if attempt_state.is_some() {
                guard.stored.prompt_images.clone()
            } else {
                images.clone()
            };
            let ready = Arc::new(tokio::sync::Notify::new());
            let budget = usage::Budget::for_session(&guard.stored, &config);
            let model = EventModel {
                before: (!approved).then(|| ready.clone()),
                client: meter.attach(client),
                window: limits.window().with_recovery({
                    let outputs = outputs.clone();
                    move |text| GeneralEnv::recoverable(&outputs, text)
                }),
                events: record_sink.clone(),
                host: self.clone(),
                session: id.to_owned(),
                images: attempt_images,
                budget,
                meter: meter.clone(),
            };
            let mut environment = GeneralEnv::new(
                cwd.clone(),
                record_sink.clone(),
                outputs,
                guard.journal(text),
                interrupt.clone(),
            )
            .with_shell(
                shell,
                hooks.clone(),
                snapshots.as_ref().is_some_and(|s| s.no_repository),
            )
            .with_turn_status(usage::TurnStatus {
                meter: meter.clone(),
                started: turn_started,
                input_limit: limits.input_limit(),
                progress: Default::default(),
            })
            .with_safety(self.home().to_path_buf(), config.deny_commands.clone())
            .with_allow_rules(self.allow_rules())
            // A linked phone can answer, so the session waits instead of refusing.
            .with_unattended(guard.stored.unattended && self.feishu_link().is_none())
            .with_approved(approved_keys);
            environment.confirm_all = self.settings().confirm_all;
            let mut agent = if let Some(r) = reply {
                // Consume the capability under the session writer BEFORE dispatch.
                // A crash from this point leaves an unapprovable Waiting state.
                if !approved {
                    guard.stored.settle_without_execution(r)?;
                }
                guard.stored.record_decision(r)?;
                self.save_session(&mut guard)?;
                events.emit(GeneralEvent::User {
                    text: text.to_owned(),
                });
                let state = guard.stored.state.clone().ok_or("Missing held state.")?;
                Agent::from_state(model, environment, &prompt, state)
            } else if let Some(value) = attempt_state {
                let mut state = value.clone();
                let user_state = if images.is_empty() {
                    json!({"role": "user", "content": text})
                } else {
                    json!({"role": "user", "content": text, "images": images})
                };
                if !state.resume_with(user_state) {
                    return Err("Review outstanding effects before continuing.".into());
                }
                Agent::from_state(model, environment, &prompt, state)
            } else {
                if prompt.starts_with(COMPACT_PREFIX) {
                    prompt = format!("{prompt}\n\nUser: {text}");
                } else {
                    prompt = text.to_owned();
                }
                Agent::new(model, environment, &prompt)
            };
            // The blocking job retains the workspace lease even if the host
            // future is dropped. A failed capture never opens the gate.
            let capture = async {
                let snapshot = if approved {
                    // The exact revision was checked under the workspace lease.
                    // Never replace it with a newer revision before dispatch.
                    guard.stored.last_after.clone()
                } else if let Some(store) = snapshots.clone() {
                    let lease = workspace.clone();
                    let revision = tokio::task::spawn_blocking(move || {
                        let _lease = lease;
                        store.commit("before message")
                    })
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| format!("Could not capture workspace before commands: {e}"))?;
                    Some(revision)
                } else {
                    None
                };
                ready.notify_one();
                Ok::<_, String>(snapshot)
            };
            let (before, mut result) = tokio::try_join!(capture, async {
                if approved {
                    let (env, calls) = agent.pending_group().ok_or("Missing held group.")?;
                    let dispatched = env.run_commands(calls).await;
                    agent
                        .accept(dispatched)
                        .map_err(|_| "Decision receipts do not match.")?;
                }
                Ok(drive(&mut agent, interrupt).await)
            })?;
            checkpoint.snapshot = before;
            if !is_follow_up {
                guard.stored.prompt = prompt;
                guard.stored.original_prompt = text.to_owned();
                guard.stored.prompt_images = images.clone();
            }
            if reply.is_none()
                && is_follow_up
                && !summary_attempted
                && !interrupt.fired()
                && usage::budget_error(&guard.stored, &config, Some(&meter)).is_none()
                && matches!(
                    result,
                    Err(jeeves_kernel::Error::Model(ModelError::ContextLimit))
                )
            {
                // This checkpoint is still local. Keep its pre-compaction state
                // before replacing the immutable prefix.
                if checkpoint.history_prefix.take().is_some() {
                    checkpoint.state = guard.stored.state.clone();
                    checkpoint.prompt.clone_from(&guard.stored.prompt);
                    checkpoint
                        .prompt_images
                        .clone_from(&guard.stored.prompt_images);
                }
                if self
                    .compact_stored(&mut guard.stored, &config)
                    .await
                    .is_ok()
                {
                    let model = agent
                        .replace_prefix(prefix, guard.stored.prompt.clone())
                        .ok_or("Cannot safely continue after compaction.")?;
                    model.window.reset();
                    // Current attachments are on the retained user exchange.
                    // The initial prompt and its images were summarized.
                    model.images.clear();
                    result = drive(&mut agent, interrupt).await;
                }
            }
            let answer = agent.answer().map(str::to_owned);
            let env = agent.environment();
            if let Some(error) = &env.journal_error {
                return Err(format!("Command journal could not be saved: {error}"));
            }
            let outcomes = env.journal.outcomes.clone();
            let awaiting = env.awaiting_user;
            (result, answer, agent.into_state(), outcomes, awaiting)
        };
        guard.stored.last_before.clone_from(&checkpoint.snapshot);
        guard.stored.last_after = None;
        meter.record(&mut guard.stored, &config, Purpose::Turn);
        let input_tokens = guard.stored.meta.input_tokens - start.input_tokens;
        let output_tokens = guard.stored.meta.output_tokens - start.output_tokens;
        let model_calls = guard.stored.meta.model_calls - start.model_calls;
        checkpoint.input_tokens = input_tokens;
        checkpoint.output_tokens = output_tokens;
        guard.stored.meta.updated_at = now_ms();
        guard.stored.meta.provider = config.provider.as_str().to_owned();
        guard.stored.meta.model = config.model.clone();
        if guard.stored.meta.title.trim().is_empty() || guard.stored.meta.title == "New session" {
            let first = text.lines().next().unwrap_or(text);
            guard.stored.meta.title = first.chars().take(60).collect();
        }

        let interrupted = matches!(result, Ok(Status::Waiting));
        let outcome = if awaiting && interrupted {
            Ok("waiting_for_user")
        } else {
            status(result)
        };
        if let Some(after) = snapshots
            .as_ref()
            .and_then(|snapshots| snapshots.commit("after message").ok())
        {
            guard.stored.last_after = Some(after.clone());
            checkpoint.after = Some(after);
        }
        guard.stored.state = Some(new_state);
        if awaiting && interrupted {
            guard
                .stored
                .request_decision(&hooks, self.settings().confirm_all)?;
        }
        let mut entries =
            std::mem::take(&mut *transcript.lock().unwrap_or_else(|e| e.into_inner()));
        if let Some(answer) = answer.as_ref().filter(|s| !s.trim().is_empty()) {
            if matches!(entries.last(), Some(TranscriptEntry::Assistant { .. })) {
                entries.pop();
            }
            entries.push(TranscriptEntry::Assistant {
                text: answer.clone(),
            });
        }
        if let Err(message) = &outcome {
            entries.push(TranscriptEntry::Error {
                message: message.clone(),
            });
            events.emit(GeneralEvent::Error {
                message: message.clone(),
            });
        }
        let files_changed = match (&snapshots, &checkpoint.snapshot, &checkpoint.after) {
            (Some(_), Some(before), Some(after)) if before == after => Some(0),
            (Some(s), Some(before), Some(after)) => {
                s.changed_files(before, after).ok().map(|v| v.len())
            }
            _ => None,
        };
        let evidence = ExecutionEvidence::for_turn(
            &outcomes,
            outcome
                .as_deref()
                .unwrap_or(if interrupted { "interrupted" } else { "error" }),
            files_changed,
        );
        checkpoint.evidence = Some(evidence.clone());
        guard.stored.transcript.append(&mut entries);
        guard.stored.undo_after = None;
        guard.stored.undo_paths.clear();
        guard.stored.undo_expected = None;
        guard
            .stored
            .push_checkpoint(checkpoint, self.settings().next_question);
        self.save_session(&mut guard)?;
        guard.clear_progress()?;
        let turn = GeneralTurn {
            evidence,
            session: guard.stored.view(),
            status: outcome.as_deref().unwrap_or("error").to_owned(),
            answer,
            model_calls,
            input_tokens,
            output_tokens,
        };
        if let Err(error) = outcome {
            return Ok((turn, Some(error)));
        }
        if !awaiting && !hooks.post_turn.trim().is_empty() {
            let event = crate::workbench::hooks::event(
                "post_turn",
                json!({
                    "session": guard.stored.meta.id,
                    "status": turn.status,
                    "answer": turn.answer,
                    "model_calls": model_calls,
                    "input_tokens": input_tokens,
                    "output_tokens": output_tokens
                }),
            );
            let _ = crate::workbench::hooks::run(&hooks.post_turn, "post_turn", &event, &cwd).await;
        }
        events.emit(GeneralEvent::TurnDone {
            evidence: Box::new(turn.evidence.clone()),
            status: turn.status.clone(),
            answer: turn.answer.clone(),
            model_calls,
            input_tokens,
            output_tokens,
        });
        Ok((turn, None))
    }
}

impl BusyGuard {
    pub(crate) async fn resume_decision(
        &self,
        reply: DecisionReply,
        emit: Arc<dyn Fn(GeneralEvent) + Send + Sync>,
    ) -> Result<GeneralTurn, String> {
        let (turn, error) = self
            .host
            .send_claimed_message_report(self, &reply.display(), Vec::new(), Some(&reply), emit)
            .await?;
        error.map_or(Ok(turn), Err)
    }

    pub(crate) async fn send_message(
        &self,
        text: &str,
        images: Vec<String>,
        emit: Arc<dyn Fn(GeneralEvent) + Send + Sync>,
    ) -> Result<GeneralTurn, String> {
        let (turn, error) = self
            .host
            .send_claimed_message_report(self, text, images, None, emit)
            .await?;
        error.map_or(Ok(turn), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::GeneralHost;

    #[test]
    fn busy_turn_keeps_steering_and_follow_up_messages_separate() {
        let home = tempfile::tempdir().unwrap();
        let host = GeneralHost::open(home.path()).unwrap();
        let id = "session";
        assert!(!host.enqueue_while_busy(id, "early", false));

        let turn = host.claim_turn(id).unwrap();
        let first_turn = host.active_turn_id(id).unwrap();
        assert!(first_turn.starts_with("turn-"));
        assert!(host.claim_turn(id).is_err());
        assert!(host.enqueue_while_busy(id, "same", false));
        assert!(host.enqueue_while_busy(id, "same", true));
        assert_eq!(host.steering_messages(id), ["same"]);
        assert_eq!(host.pending_messages(id), ["same"]);
        assert!(host.unqueue_message(id, "same", true));
        assert!(!host.unqueue_message(id, "same", true));
        assert_eq!(host.steering_messages(id), ["same"]);
        assert!(host.enqueue_while_busy(id, "same", true));
        assert!(host.unqueue_message(id, "same", false));
        assert!(!host.unqueue_message(id, "same", false));
        assert_eq!(host.pending_messages(id), ["same"]);

        drop(turn);
        assert_eq!(host.active_turn_id(id), None);
        assert!(!host.enqueue_while_busy(id, "late", false));
        assert!(!host.enqueue_while_busy(id, "late", true));
        assert_eq!(host.queued_messages(id), ["same"]);
    }

    #[test]
    fn queues_survive_host_restart_and_drain_once() {
        let home = tempfile::tempdir().unwrap();
        let host = GeneralHost::open(home.path()).unwrap();
        let id = "durable";
        let turn = host.claim_turn(id).unwrap();
        let turn_id = host.active_turn_id(id).unwrap();
        assert!(turn_id.starts_with("turn-"));
        assert!(host.enqueue_while_busy(id, "steer me", false));
        assert!(host.enqueue_while_busy(id, "next turn", true));
        drop(turn);
        drop(host);
        let reopened = GeneralHost::open(home.path()).unwrap();
        assert_eq!(reopened.steering_messages(id), ["steer me"]);
        assert_eq!(reopened.pending_messages(id), ["next turn"]);
        assert!(reopened.unqueue_message(id, "steer me", false));
        assert_eq!(reopened.take_queued(id), Vec::<String>::new());
        assert_eq!(reopened.take_pending(id).as_deref(), Some("next turn"));
        assert_eq!(reopened.take_pending(id), None);
        drop(reopened);
        let third = GeneralHost::open(home.path()).unwrap();
        assert!(third.queued_messages(id).is_empty());
    }

    #[test]
    fn queue_updates_are_shared_between_hosts_and_concurrent_producers() {
        let home = tempfile::tempdir().unwrap();
        let first = GeneralHost::open(home.path()).unwrap();
        let second = GeneralHost::open(home.path()).unwrap();
        let id = "shared";
        assert!(first.enqueue_message(id, "one"));
        assert!(second.enqueue_message(id, "two"));
        assert_eq!(first.steering_messages(id), ["one", "two"]);
        assert_eq!(second.take_queued(id), ["one", "two"]);
        assert!(first.steering_messages(id).is_empty());

        let left = first.clone();
        let right = second.clone();
        let producer = move |host: GeneralHost, prefix: &'static str| {
            std::thread::spawn(move || {
                for index in 0..25 {
                    assert!(host.enqueue_pending(id, &format!("{prefix}-{index}")));
                }
            })
        };
        producer(left, "left").join().unwrap();
        producer(right, "right").join().unwrap();
        let items = first.pending_messages(id);
        assert_eq!(items.len(), 50);
        for prefix in ["left", "right"] {
            for index in 0..25 {
                assert!(items.contains(&format!("{prefix}-{index}")));
            }
        }
        assert_eq!(second.take_pending(id).as_deref(), Some("left-0"));
    }
}
