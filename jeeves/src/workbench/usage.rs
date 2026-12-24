//! Account at the provider request boundary. Kernel history can be restored,
//! forked, compacted or rewound without charging for the same results twice.
use super::*;
use jeeves_models::RequestEvent;
use std::time::Instant;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub(super) struct Totals {
    calls: u64,
    input: u64,
    cached: u64,
    output: u64,
    missing_usage: u64,
}

impl Totals {
    fn apply(&mut self, event: RequestEvent) {
        match event {
            RequestEvent::Started { .. } => {
                self.calls += 1;
                self.missing_usage += 1;
            }
            RequestEvent::Reported(item) => {
                if item.input.is_some() && item.output.is_some() {
                    self.missing_usage = self.missing_usage.saturating_sub(1);
                }
                let input = item.input.unwrap_or(0);
                self.input = self.input.saturating_add(input);
                self.cached = self
                    .cached
                    .saturating_add(item.cached.unwrap_or(0).min(input));
                self.output = self.output.saturating_add(item.output.unwrap_or(0));
            }
            RequestEvent::RetryScheduled { .. } => {}
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Breakdown {
    #[serde(default)]
    inference: Totals,
    compaction: Totals,
    suggestions: Totals,
    retries: Totals,
    missing_usage: u64,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Purpose {
    Turn,
    Compaction,
    Suggestions,
}

#[derive(Clone, Default)]
pub(super) struct Meter(Arc<Mutex<Vec<RequestEvent>>>);

#[derive(Clone, Copy, Debug, Serialize)]
pub(super) struct CommandFact {
    pub(super) exit_code: Option<i64>,
    pub(super) exit_cause: &'static str,
    pub(super) setup_hint: Option<&'static str>,
}

#[derive(Default)]
struct Progress {
    commands: u64,
    failed: u64,
    last: Option<CommandFact>,
}

/// Read-only facts about commands already launched in this turn. Updated by the
/// environment before the next model request reads `$JEEVES_TURN_STATUS`.
#[derive(Clone, Default)]
pub(super) struct TurnProgress(Arc<Mutex<Progress>>);

impl TurnProgress {
    fn record(&self, outcome: &CommandOutcome, visible: &str) {
        let exit_code = match outcome {
            CommandOutcome::Exit(code) => Some(*code),
            _ => None,
        };
        let exit_cause = match outcome {
            CommandOutcome::Exit(_) => "exited",
            CommandOutcome::TimedOut(_) => "timed_out",
            CommandOutcome::Blocked => "blocked",
            CommandOutcome::NoExitCode => "no_exit_code",
            CommandOutcome::Unconfirmed => "unconfirmed",
            CommandOutcome::Background => "background",
        };
        let lower = visible.to_ascii_lowercase();
        let setup_hint = [
            ("command not found", "command_not_found"),
            ("no module named", "missing_module"),
            ("module not found", "missing_module"),
            ("permission denied", "permission_denied"),
            ("no such file or directory", "missing_path"),
        ]
        .into_iter()
        .find_map(|(needle, label)| lower.contains(needle).then_some(label));
        let mut progress = self.0.lock().unwrap_or_else(|e| e.into_inner());
        progress.commands = progress.commands.saturating_add(1);
        if !outcome.succeeded() {
            progress.failed = progress.failed.saturating_add(1);
        }
        progress.last = Some(CommandFact {
            exit_code,
            exit_cause,
            setup_hint,
        });
    }

    fn snapshot(&self) -> Value {
        let progress = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let last = progress.last;
        json!({
            "commands_started": progress.commands,
            "commands_failed": progress.failed,
            "last_exit_cause": last.map(|fact| fact.exit_cause),
            "last_exit_code": last.and_then(|fact| fact.exit_code),
            "last_setup_hint": last.and_then(|fact| fact.setup_hint),
        })
    }
}

pub(super) struct TurnStatus {
    pub(super) meter: Meter,
    pub(super) started: Instant,
    pub(super) input_limit: u64,
    pub(super) progress: TurnProgress,
}

impl TurnStatus {
    pub(super) fn record_outcome(&self, outcome: &CommandOutcome, visible: &str) {
        self.progress.record(outcome, visible);
    }
}

impl TurnStatus {
    pub(super) fn snapshot(&self) -> Value {
        let mut totals = Totals::default();
        let mut last_input = None;
        let mut cache_known = true;
        for event in self
            .meter
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .copied()
        {
            totals.apply(event);
            match event {
                RequestEvent::Started { .. } => last_input = None,
                RequestEvent::Reported(usage) => {
                    last_input = usage.input;
                    cache_known &= usage.cached.is_some();
                }
                RequestEvent::RetryScheduled { .. } => {}
            }
        }
        let uncached_input =
            (cache_known && totals.missing_usage == 0).then(|| totals.input - totals.cached);
        let mut snapshot = json!({
            "elapsed_ms": self.started.elapsed().as_millis() as u64,
            "model_requests": totals.calls,
            "missing_usage_requests": totals.missing_usage,
            "last_request_input_tokens": last_input,
            "input_window_tokens": self.input_limit,
            "remaining_input_tokens_estimate": last_input.map(|used| self.input_limit.saturating_sub(used)),
            "context_percent_used": last_input.map(|used| {
                if self.input_limit > 0 {
                    ((used as f64 / self.input_limit as f64) * 100.0).round() as u64
                } else {
                    100
                }
            }),
            "uncached_input_tokens": uncached_input,
        });
        if let (Some(target), Some(extra)) = (
            snapshot.as_object_mut(),
            self.progress.snapshot().as_object(),
        ) {
            for (key, value) in extra {
                target.insert(key.clone(), value.clone());
            }
        }
        snapshot
    }
}

impl Meter {
    #[cfg(test)]
    pub(super) fn evaluation(&self, elapsed: std::time::Duration) -> Value {
        let mut totals = Totals::default();
        for event in self.0.lock().unwrap().iter().copied() {
            totals.apply(event);
        }
        json!({"totals": totals, "elapsed_ms": elapsed.as_millis()})
    }

    pub(super) fn attach(&self, client: Client) -> Client {
        let events = self.0.clone();
        client.with_request_observer(move |event| {
            events.lock().unwrap_or_else(|e| e.into_inner()).push(event);
        })
    }

    pub(super) fn record(
        &self,
        stored: &mut StoredSession,
        config: &GeneralConfig,
        purpose: Purpose,
    ) {
        let mut totals = Totals::default();
        let mut retry = false;
        for event in self.0.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            match event {
                RequestEvent::Started { retry: is_retry } => retry = is_retry,
                RequestEvent::Reported(item) if matches!(purpose, Purpose::Turn) => {
                    stored.last_input = item.input.unwrap_or_default();
                    stored.last_cached = item.cached.unwrap_or_default().min(stored.last_input);
                }
                RequestEvent::RetryScheduled { .. } => continue,
                _ => {}
            }
            totals.apply(event);
            if retry {
                stored.usage_details.retries.apply(event);
            }
            match purpose {
                Purpose::Compaction => stored.usage_details.compaction.apply(event),
                Purpose::Suggestions => stored.usage_details.suggestions.apply(event),
                Purpose::Turn => stored.usage_details.inference.apply(event),
            }
        }
        stored.usage_details.missing_usage += totals.missing_usage;
        let meta = &mut stored.meta;
        meta.model_calls = meta.model_calls.saturating_add(totals.calls);
        meta.input_tokens = meta.input_tokens.saturating_add(totals.input);
        meta.cached_tokens = meta.cached_tokens.saturating_add(totals.cached);
        meta.output_tokens = meta.output_tokens.saturating_add(totals.output);
        if let Some(pricing) = model_pricing(&config.model) {
            meta.cost_usd += ((totals.input - totals.cached) as f64 * pricing.input_per_m
                + totals.cached as f64 * pricing.cached_per_m
                + totals.output as f64 * pricing.output_per_m)
                / 1_000_000.0;
            meta.cost_known |= totals.calls > totals.missing_usage;
        }
    }
}

/// Explicit per-session cost limit. Checked before every paid model request,
/// including retries; once a prior request's cost is unknown it fails closed.
#[derive(Clone)]
pub(super) struct Budget {
    limit_usd: f64,
    base_spent: f64,
    base_calls: u64,
    base_missing: u64,
    base_known: bool,
    pricing: Option<(f64, f64, f64)>,
}

impl Budget {
    pub(super) fn for_session(stored: &StoredSession, config: &GeneralConfig) -> Option<Self> {
        let limit_usd = stored.max_cost_usd?;
        let pricing = model_pricing(&config.model)
            .map(|price| (price.input_per_m, price.cached_per_m, price.output_per_m));
        Some(Self {
            limit_usd,
            base_spent: stored.meta.cost_usd,
            base_calls: stored.meta.model_calls,
            base_missing: stored.usage_details.missing_usage,
            base_known: stored.meta.cost_known,
            pricing,
        })
    }

    pub(super) fn refusal(&self, meter: Option<&Meter>) -> Option<&'static str> {
        let mut totals = Totals::default();
        if let Some(meter) = meter {
            let events = meter.0.lock().unwrap_or_else(|e| e.into_inner());
            for event in events.iter().copied() {
                totals.apply(event);
            }
        }
        let calls = self.base_calls.saturating_add(totals.calls);
        if calls == 0 {
            return None;
        }
        let missing = self.base_missing.saturating_add(totals.missing_usage);
        let local_known = totals.calls > totals.missing_usage;
        let known = self.pricing.is_some() && missing == 0 && (self.base_known || local_known);
        let Some((input, cached, output)) = self.pricing else {
            return Some("the session's cost is unknown");
        };
        if !known {
            return Some("the session's cost is unknown");
        }
        let spent = self.base_spent
            + ((totals.input.saturating_sub(totals.cached) as f64) * input
                + totals.cached as f64 * cached
                + totals.output as f64 * output)
                / 1_000_000.0;
        (spent >= self.limit_usd).then_some("the session's cost limit is reached")
    }

    pub(super) fn allows(&self, meter: &Meter) -> bool {
        self.refusal(Some(meter)).is_none()
    }
}

pub(super) fn budget_error(
    stored: &StoredSession,
    config: &GeneralConfig,
    meter: Option<&Meter>,
) -> Option<String> {
    let budget = Budget::for_session(stored, config)?;
    budget
        .refusal(meter)
        .map(|reason| format!("Cost budget stopped: {reason}; no new model request was sent."))
}

impl GeneralHost {
    /// Background follow-ups check the linked session's root budget without
    /// taking its writer lock. The session file is read atomically.
    pub(crate) fn session_budget_error(&self, session: &str) -> io::Result<Option<String>> {
        let path = self.session_path(session)?;
        let stored: StoredSession = serde_json::from_slice(&std::fs::read(path)?)?;
        let config = apply_gateway_route(&stored.config.clone().unwrap_or_else(|| self.config()));
        Ok(budget_error(&stored, &config, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeeves_kernel::Usage;

    #[test]
    fn status_is_read_only_and_does_not_guess_missing_usage() {
        let meter = Meter::default();
        let status = TurnStatus {
            meter: meter.clone(),
            started: Instant::now(),
            input_limit: 1000,
            progress: TurnProgress::default(),
        };
        meter.0.lock().unwrap().extend([
            RequestEvent::Started { retry: false },
            RequestEvent::Reported(Usage {
                input: Some(120),
                cached: Some(20),
                output: Some(3),
                ..Usage::default()
            }),
        ]);
        let snapshot = status.snapshot();
        assert_eq!(snapshot["model_requests"], 1);
        assert_eq!(snapshot["remaining_input_tokens_estimate"], 880);
        assert_eq!(snapshot["uncached_input_tokens"], 100);
        meter
            .0
            .lock()
            .unwrap()
            .push(RequestEvent::Started { retry: false });
        let snapshot = status.snapshot();
        assert_eq!(snapshot["model_requests"], 2);
        assert_eq!(snapshot["missing_usage_requests"], 1);
        assert!(snapshot["last_request_input_tokens"].is_null());
        assert!(snapshot["uncached_input_tokens"].is_null());
        let mut stored = StoredSession::default();
        meter.record(&mut stored, &GeneralConfig::default(), Purpose::Turn);
        assert_eq!(stored.meta.model_calls, 2);
        assert_eq!(stored.meta.input_tokens, 120);
    }

    #[test]
    fn prices_are_applied_once_at_request_time_and_cache_is_a_subset() {
        let mut stored = StoredSession::default();
        let meter = Meter::default();
        for (model, purpose) in [
            ("gpt-4o-mini", Purpose::Turn),
            ("deepseek-flash", Purpose::Suggestions),
        ] {
            let config = GeneralConfig {
                model: model.into(),
                ..Default::default()
            };
            meter.0.lock().unwrap().extend([
                RequestEvent::Started { retry: false },
                RequestEvent::Reported(Usage {
                    input: Some(100),
                    cached: Some(60),
                    output: Some(10),
                    reasoning: Some(7),
                }),
            ]);
            meter.record(&mut stored, &config, purpose);
            // A second drain cannot charge the previous request again.
            meter.record(&mut stored, &config, purpose);
        }
        let meta = &stored.meta;
        assert_eq!(
            (
                meta.model_calls,
                meta.input_tokens,
                meta.cached_tokens,
                meta.output_tokens
            ),
            (2, 200, 120, 20)
        );
        let expected =
            (40.0 * 0.15 + 60.0 * 0.075 + 10.0 * 0.6 + 40.0 * 0.3 + 60.0 * 0.006 + 10.0 * 1.2)
                / 1_000_000.0;
        assert!(meta.cost_known && (meta.cost_usd - expected).abs() < 1e-12);
        assert_eq!(stored.usage_details.inference.input, 100);
        assert_eq!(stored.usage_details.suggestions.input, 100);
        assert_eq!(stored.last_cached, 60);
    }

    #[test]
    fn turn_status_reports_only_recorded_command_facts() {
        let meter = Meter::default();
        let status = TurnStatus {
            meter,
            started: Instant::now(),
            input_limit: 1000,
            progress: TurnProgress::default(),
        };
        let initial = status.snapshot();
        assert_eq!(initial["commands_started"], 0);
        assert!(initial["last_exit_cause"].is_null());
        status.record_outcome(&CommandOutcome::Exit(127), "bash: foo: command not found");
        status.record_outcome(&CommandOutcome::TimedOut(2), "partial");
        let snapshot = status.snapshot();
        assert_eq!(snapshot["commands_started"], 2);
        assert_eq!(snapshot["commands_failed"], 2);
        assert_eq!(snapshot["last_exit_cause"], "timed_out");
        assert!(snapshot["last_exit_code"].is_null());
        assert!(snapshot["last_setup_hint"].is_null());
        status.record_outcome(&CommandOutcome::Exit(127), "bash: foo: command not found");
        let snapshot = status.snapshot();
        assert_eq!(snapshot["last_exit_code"], 127);
        assert_eq!(snapshot["last_setup_hint"], "command_not_found");
    }
    #[test]
    fn budget_stops_before_new_requests_and_fails_closed_on_unknown_cost() {
        let config = GeneralConfig {
            model: "gpt-6.2-sol".into(),
            ..Default::default()
        };
        let mut stored = StoredSession {
            max_cost_usd: Some(0.25),
            ..Default::default()
        };
        let budget = Budget::for_session(&stored, &config).unwrap();
        assert_eq!(budget.refusal(None), None);
        stored.meta.model_calls = 1;
        stored.meta.cost_known = true;
        stored.meta.cost_usd = 0.50;
        let budget = Budget::for_session(&stored, &config).unwrap();
        assert_eq!(
            budget.refusal(None),
            Some("the session's cost limit is reached")
        );
        stored.meta.cost_usd = 0.10;
        let budget = Budget::for_session(&stored, &config).unwrap();
        assert_eq!(budget.refusal(None), None);
        stored.usage_details.missing_usage = 1;
        let budget = Budget::for_session(&stored, &config).unwrap();
        assert_eq!(budget.refusal(None), Some("the session's cost is unknown"));

        let mut custom = stored.clone();
        custom.usage_details.missing_usage = 0;
        let custom_config = GeneralConfig {
            model: "custom-unpriced-model".into(),
            ..Default::default()
        };
        let budget = Budget::for_session(&custom, &custom_config).unwrap();
        assert_eq!(budget.refusal(None), Some("the session's cost is unknown"));

        let mut fresh = StoredSession {
            max_cost_usd: Some(0.0001),
            ..Default::default()
        };
        let budget = Budget::for_session(&fresh, &config).unwrap();
        let meter = Meter::default();
        meter.0.lock().unwrap().extend([
            RequestEvent::Started { retry: false },
            RequestEvent::Reported(jeeves_kernel::Usage {
                input: Some(1_000_000),
                output: Some(10_000),
                cached: Some(0),
                reasoning: None,
            }),
        ]);
        assert!(!budget.allows(&meter));
        assert!(!budget.allows(&meter.clone()));
        assert!(usage_error(&fresh, &config, &meter).is_some());
        fresh.max_cost_usd = None;
        assert!(usage_error(&fresh, &config, &meter).is_none());

        let empty_meter = Meter::default();
        fresh.max_cost_usd = Some(10.0);
        let budget = Budget::for_session(&fresh, &config).unwrap();
        assert!(budget.allows(&empty_meter));
        empty_meter
            .0
            .lock()
            .unwrap()
            .push(RequestEvent::Started { retry: false });
        assert!(!budget.allows(&empty_meter));
    }

    fn usage_error(
        stored: &StoredSession,
        config: &GeneralConfig,
        meter: &Meter,
    ) -> Option<String> {
        budget_error(stored, config, Some(meter))
    }
}
