//! Optional follow-ups are isolated from the primary model loop.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Suggestion {
    pub(super) turn: String,
    // None is a new offer. Claim it durably before calling the provider.
    // An empty result is spent, even after a timeout or service restart.
    results: Option<Vec<String>>,
}

impl Suggestion {
    pub(super) fn new(session: &str, n: u64) -> Self {
        // Rewind can reuse n, including in sessions without Git.
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self {
            turn: format!("{session}-{n}-{stamp}"),
            results: None,
        }
    }
}

fn response(turn: Option<&str>, items: &[String]) -> Value {
    json!({"turn": turn, "status": if items.is_empty() { "skipped" } else { "ready" },
           "text": items.first().map_or("", String::as_str), "suggestions": items})
}

fn parse(text: &str) -> Vec<String> {
    fn collect<'a>(items: impl Iterator<Item = &'a str>) -> Vec<String> {
        items
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .take(3)
            .map(|item| item.chars().take(120).collect())
            .collect()
    }

    let text = text
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    // An empty or incomplete list is never a plain-text draft.
    if text.starts_with(['[', '{']) || text == "null" {
        let items: Vec<String> = serde_json::from_str(text).unwrap_or_default();
        return collect(items.iter().map(String::as_str));
    }
    collect(text.lines().map(|line| {
        line.trim()
            .trim_start_matches(['-', '*', '•'])
            .trim_start_matches(|ch: char| ch.is_ascii_digit() || ch == '.')
            .trim()
            .trim_matches('"')
    }))
}

impl GeneralHost {
    /// Turning suggestions off withdraws any offer and drops in-flight replies.
    pub async fn clear_suggestion(&self, id: &str) -> Result<(), String> {
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        if guard.stored.suggestion.is_some() {
            guard.stored.suggestion = None;
            guard.save().map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub async fn dismiss_suggestion(&self, id: &str, turn: Option<&str>) -> Result<Value, String> {
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        if guard
            .stored
            .suggestion
            .as_ref()
            .is_some_and(|s| Some(s.turn.as_str()) == turn)
        {
            guard.stored.suggestion = None;
            guard.save().map_err(|e| e.to_string())?;
        }
        Ok(response(turn, &[]))
    }

    /// The turn is an opaque correlation key, never extra user input.
    pub async fn suggestion(&self, id: &str, turn: Option<&str>) -> Result<Value, String> {
        let slot = self.slot(id).await?;
        let (config, context) = {
            let mut guard = slot.lock().await;
            let _writer = guard.begin_update()?;
            guard.ensure_settled()?;
            if self.is_busy(id) || !self.settings().next_question {
                guard.stored.suggestion = None;
                return Ok(response(turn, &[]));
            }
            let config =
                apply_gateway_route(&guard.stored.config.clone().unwrap_or_else(|| self.config()));
            let Some(current) = guard
                .stored
                .suggestion
                .as_mut()
                .filter(|s| Some(s.turn.as_str()) == turn)
            else {
                return Ok(response(turn, &[]));
            };
            if let Some(cached) = &current.results {
                return Ok(response(turn, cached));
            }
            current.results = Some(Vec::new());
            guard.save().map_err(|e| e.to_string())?;
            if usage::budget_error(&guard.stored, &config, None).is_some() {
                return Ok(response(turn, &[]));
            }
            let context = guard.stored.suggestion_context();
            (config, context)
        };
        let (key, extra_headers, auth_base) = self.resolve_credentials(&config).await?;
        let base = auth_base.or_else(|| config.api_base.clone());
        let mut client = build_general_client(
            &config,
            &key,
            &extra_headers,
            base.as_deref(),
            self.reasoning(&config, &config.reasoning)?,
        )?;
        let prompt = format!(
            "Suggest up to 3 short next steps the user could ask for in this coding session. \
             Reply with ONLY a JSON array of strings, each under 12 words, no markdown.\n\n{context}"
        );
        let request = Request {
            prompt: &prompt,
            action: None,
            history: &[],
            images: &[],
        };
        let meter = Meter::default();
        client = meter.attach(client);
        let result = tokio::time::timeout(
            Duration::from_secs(45),
            jeeves_kernel::Model::complete(&mut client, request),
        )
        .await;
        let result = result
            .map_err(|_| "suggestion request timed out".to_owned())
            .and_then(|reply| reply.map_err(model_error_text))
            .map(|reply| parse(&reply.text));
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        meter.record(&mut guard.stored, &config, Purpose::Suggestions);
        // A cancellation or newer turn can arrive while the request is in flight.
        let enabled = self.settings().next_question;
        if !enabled {
            guard.stored.suggestion = None;
        }
        let mut body = response(turn, &[]);
        if enabled
            && let Some(current) = &mut guard.stored.suggestion
            && Some(current.turn.as_str()) == turn
            && let Ok(items) = &result
        {
            current.results = Some(items.clone());
            body = response(turn, items);
        }
        self.save_session(&mut guard)?;
        result.map(|_| body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_or_invalid_lists_are_not_drafts() {
        for raw in [
            "[]",
            "[\"  \"]",
            "```json\n[]\n```",
            "[null]",
            "null",
            "[\"unfinished",
        ] {
            let items = parse(raw);
            assert_eq!(response(Some("1"), &items)["status"], "skipped", "{raw}");
        }
        assert_eq!(parse("```json\n[\" Next \"]\n```"), ["Next"]);
        assert_eq!(parse("1. First\n- Second"), ["First", "Second"]);
    }
}
