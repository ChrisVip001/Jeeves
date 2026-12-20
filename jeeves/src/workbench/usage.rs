//! Account at the provider request boundary. Kernel history can be restored,
//! forked, compacted or rewound without charging for the same results twice.
use super::*;
use jeeves_models::RequestEvent;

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

#[derive(Default)]
pub(super) struct Meter(Arc<Mutex<Vec<RequestEvent>>>);

impl Meter {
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
