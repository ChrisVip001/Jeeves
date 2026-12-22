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

pub(super) struct TurnStatus {
    pub(super) meter: Meter,
    pub(super) started: Instant,
    pub(super) input_limit: u64,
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
            }
        }
        let uncached_input =
            (cache_known && totals.missing_usage == 0).then(|| totals.input - totals.cached);
        json!({
            "elapsed_ms": self.started.elapsed().as_millis() as u64,
            "model_requests": totals.calls,
            "missing_usage_requests": totals.missing_usage,
            "last_request_input_tokens": last_input,
            "input_window_tokens": self.input_limit,
            "remaining_input_tokens_estimate": last_input.map(|used| self.input_limit.saturating_sub(used)),
            "uncached_input_tokens": uncached_input,
        })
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
            (40.0 * 0.15 + 60.0 * 0.075 + 10.0 * 0.6 + 40.0 * 0.27 + 60.0 * 0.07 + 10.0 * 1.1)
                / 1_000_000.0;
        assert!(meta.cost_known && (meta.cost_usd - expected).abs() < 1e-12);
        assert_eq!(stored.usage_details.inference.input, 100);
        assert_eq!(stored.usage_details.suggestions.input, 100);
        assert_eq!(stored.last_cached, 60);
    }
}
