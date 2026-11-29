//! Auto-select the model by task tier (the task-tier abstraction:
//! "You don't pick the model, the task does.").
//!
//! Routing is a **server-side policy**, not a model capability — the same human-authorization
//! boundary as `/model`: the model has no tool to change models, and the user's pin (active profile)
//! always wins. In `fixed` mode (the default, also when the routes file is absent) this whole module is transparent.

use jeeves_config::routes::{RouteFile, RouteMode, TIERS, load_routes};
use jeeves_protocol::{ErrorObject, codes};
use jeeves_provider::{Resolved, tokens};

use crate::Server;

/// Lower bound of the fuzzy band: below it, a message is obviously chat (a quick question, a small
/// errand) and not worth a classify call; above half the window, L0 already rules reasoning directly.
/// Classification happens only inside this band — without it, pure rules; this classifier is an optional extra.
const CLASSIFY_MIN_TOKENS: usize = 2_000;

/// Does this estimate fall in the fuzzy band where "L0 is unsure"?
pub(crate) fn needs_classify(estimated_tokens: usize, chat_window: u32) -> bool {
    let half = (chat_window as u64 / 2).max(1) as usize;
    estimated_tokens >= CLASSIFY_MIN_TOKENS && estimated_tokens < half
}

/// Parse the classifier's reply. **fail-open**: vague, extra words, no mention of reasoning —
/// all treated as chat. Misjudging as chat costs one extra round of the ordinary model; misjudging as
/// reasoning wastes money on the expensive model, so bias conservative.
pub(crate) fn parse_tier_reply(text: &str) -> Option<&'static str> {
    let first = text.trim().to_lowercase();
    if first.is_empty() {
        return None;
    }
    if first.starts_with("reasoning") {
        Some("reasoning")
    } else {
        None
    }
}

/// Token estimate over half the chat tier's window → switch to the reasoning tier.
/// The threshold follows the chat tier's own context window (self-tuning); no new knob.
pub(crate) fn pick_tier(estimated_tokens: usize, chat_window: u32) -> &'static str {
    let half = (chat_window as u64 / 2).max(1) as usize;
    if estimated_tokens >= half {
        "reasoning"
    } else {
        "chat"
    }
}

/// Validate a declared tier. A typo must be refused, not silently read as "chat": the caller
/// (task API / webhook / task card) pinned a tier precisely so it would not be guessed at.
pub(crate) fn clean_tier(raw: Option<&str>) -> Result<Option<String>, ErrorObject> {
    let Some(text) = raw.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    if TIERS.contains(&text) {
        return Ok(Some(text.to_string()));
    }
    Err(ErrorObject {
        code: codes::INVALID_PARAMS,
        message: format!("tier must be one of {} — got '{text}'", TIERS.join(" / ")),
        data: None,
    })
}

/// Tier → profile id fallback chain (missing table entries fall through level by level; the last hop is active):
/// `reasoning` → `chat` → active; `fast` → `chat` → active; `chat` → active.
/// A deleted profile referenced by the table falls back in `resolved_profile` — this only looks up the table.
pub(crate) fn profile_for_tier(
    routes: &RouteFile,
    tier: &str,
    active_id: Option<&str>,
) -> Option<String> {
    let chat = routes
        .routes
        .get("chat")
        .cloned()
        .or_else(|| active_id.map(str::to_string));
    match tier {
        "reasoning" => routes.routes.get("reasoning").cloned().or(chat),
        "fast" => routes.routes.get("fast").cloned().or(chat),
        _ => chat,
    }
}

/// The L1 classifier (the same cheap-model pattern as gate/judge): no tools, reads only the message,
/// replies with one word. Any failure returns None (the caller keeps the L0 conclusion).
async fn classify_tier(cheap: &Resolved, message: &str) -> Option<String> {
    use jeeves_provider::{ContentBlock, CreateRequest, Message};

    const MAX_TOKENS: i32 = 256;
    let system = "Decide whether this user message needs deep reasoning (multi-step arithmetic, long chains of derivation, complex planning, code architecture design). Everyday Q&A, tool calls and rewriting all count as chat.\nReply with one word: reasoning or chat. Nothing else.";
    let response = cheap
        .client
        .create(CreateRequest {
            cache_prefix: None,
            model: cheap.small_model.clone(),
            system: Some(system.to_string()),
            messages: vec![Message::user_text(format!(
                "<message>\n{}\n</message>",
                message.chars().take(4_000).collect::<String>()
            ))],
            tools: Vec::new(),
            max_tokens: MAX_TOKENS,
        })
        .await
        .ok()?;
    let text = response
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    parse_tier_reply(&text).map(str::to_string)
}

/// BYOK profiles eligible for automatic quota/network rescue (product decision 3).
/// Rescue only makes sense when a **platform** model is active: otherwise there is no platform
/// quota to exhaust. A profile needs its own credential source, so a keyless local model is not
/// silently chosen as a paid fallback. Pure so the policy is pinned without a live Server.
fn byok_rescue_ids(file: &jeeves_config::models::ModelsFile, enabled: bool) -> Vec<String> {
    if !enabled {
        return Vec::new();
    }
    let active_is_platform = file
        .active
        .as_deref()
        .and_then(|id| jeeves_config::models::find(file, id))
        .is_some_and(|p| p.origin == jeeves_config::models::ModelOrigin::Platform);
    if !active_is_platform {
        return Vec::new();
    }
    file.profiles
        .iter()
        .filter(|p| {
            p.origin != jeeves_config::models::ModelOrigin::Platform && p.key_source.is_some()
        })
        .map(|p| p.id.clone())
        .collect()
}

/// Which platform profile serves a capability line. Only when a platform profile is active —
/// a BYOK/local active profile never silently inherits a platform line and its quota.
fn profile_id_for_line(file: &jeeves_config::models::ModelsFile, line: &str) -> Option<String> {
    let active_is_platform = file
        .active
        .as_deref()
        .and_then(|id| jeeves_config::models::find(file, id))
        .is_some_and(|p| p.origin == jeeves_config::models::ModelOrigin::Platform);
    if !active_is_platform {
        return None;
    }
    file.profiles
        .iter()
        .find(|p| {
            p.origin == jeeves_config::models::ModelOrigin::Platform && p.line.as_str() == line
        })
        .map(|p| p.id.clone())
}

impl Server {
    /// Capability-line routing (WP5b): when a turn carries a video, use the platform's
    /// `video-understanding` profile if one exists. The person cannot choose or switch these
    /// platform profiles; the platform decides per capability. Never redirects a BYOK/local
    /// active profile — that would silently spend quota they did not agree to.
    pub(crate) fn resolved_for_line(
        &self,
        base: Resolved,
        line: &str,
    ) -> (Resolved, Option<String>, Option<String>) {
        if line == "language" {
            return (base, None, None);
        }
        let chosen = {
            let file = self
                .host
                .models
                .read()
                .expect("the models lock should not be poisoned");
            profile_id_for_line(&file, line)
        };
        let Some(id) = chosen else {
            return (base, None, None);
        };
        match self.resolved_profile(&id) {
            Ok(resolved) => (resolved, Some(format!("line:{line} → {id}")), Some(id)),
            Err(why) => {
                eprintln!("(jeeves) capability-line profile '{id}' unavailable: {why}");
                (base, None, None)
            }
        }
    }

    /// Run once per turn: decide which profile this turn uses. `base` is the active profile's resolution —
    /// in fixed mode, when the same profile is selected, or on any failure, it is returned as-is
    /// (fail-open; routing must never blow up a turn; the fallback reason goes into `route_reason`, unhidden).
    pub(crate) async fn resolved_for_turn(
        &self,
        base: Resolved,
        classifier: &Resolved,
        message: &str,
        tier: Option<&str>,
    ) -> (Resolved, Option<String>, Option<String>) {
        let routes = load_routes(&self.settings().home);
        let active_id = {
            let file = self
                .host
                .models
                .read()
                .expect("the models lock should not be poisoned");
            file.active.clone()
        };
        if let Some(tier) = tier {
            let Some(profile_id) = profile_for_tier(&routes, tier, active_id.as_deref()) else {
                return (
                    base,
                    Some(format!(
                        "tier:{tier}: no profile available, running the active one"
                    )),
                    None,
                );
            };
            if active_id.as_deref() == Some(profile_id.as_str()) {
                return (
                    base,
                    Some(format!("tier:{tier} → {profile_id} (current)")),
                    Some(profile_id),
                );
            }
            return match self.resolved_profile(&profile_id) {
                Ok(resolved) => (
                    resolved,
                    Some(format!("tier:{tier} → {profile_id}")),
                    Some(profile_id),
                ),
                Err(why) => (base, Some(format!("fallback: {why}")), None),
            };
        }
        let mode = match std::env::var("JEEVES_MODEL_ROUTE").as_deref() {
            Ok("auto") => RouteMode::Auto,
            Ok("fixed") => RouteMode::Fixed,
            _ => routes.mode,
        };
        if mode != RouteMode::Auto {
            return (base, None, None);
        }
        let estimated = tokens::estimate_text(message);
        let window = base.context_window();
        let mut tier: String = pick_tier(estimated, window).to_string();
        if needs_classify(estimated, window)
            && let Some(said) = classify_tier(classifier, message).await
        {
            tier = said;
        }
        let Some(profile_id) = profile_for_tier(&routes, &tier, active_id.as_deref()) else {
            return (
                base,
                Some("auto: no profile available, running the active one".to_string()),
                None,
            );
        };
        if active_id.as_deref() == Some(profile_id.as_str()) {
            return (base, None, None);
        }
        match self.resolved_profile(&profile_id) {
            Ok(resolved) => (
                resolved,
                Some(format!("auto:{tier} → {profile_id}")),
                Some(profile_id),
            ),
            Err(why) => (base, Some(format!("fallback: {why}")), None),
        }
    }

    /// The person's backup profiles for this turn, resolved, in the order they listed them.
    ///
    /// An entry that no longer resolves, or that names the model this turn already uses, is
    /// skipped with a stderr line: a broken backup must not block the turn, and asking the same
    /// model twice is just a slower failure.
    pub(crate) fn fallback_targets(&self, current: &Resolved) -> Vec<(String, Resolved, bool)> {
        let routes = load_routes(&self.settings().home);
        let identity = |model: &Resolved| {
            (
                model.provider_id.clone(),
                model.model.clone(),
                model.client.continuation_route(&model.model),
            )
        };
        let mut seen = vec![identity(current)];
        let mut targets = Vec::new();
        for id in routes.fallback {
            let resolved = match self.resolved_profile(&id) {
                Ok(resolved) => resolved,
                Err(why) => {
                    eprintln!("(jeeves) fallback profile skipped: {why}");
                    continue;
                }
            };
            let key = identity(&resolved);
            if seen.contains(&key) {
                eprintln!(
                    "(jeeves) fallback profile '{id}' skipped: {} / {} is already in the chain",
                    key.0, key.1
                );
                continue;
            }
            seen.push(key);
            targets.push((id, resolved, false));
        }
        let candidates: Vec<String> = {
            let file = self
                .host
                .models
                .read()
                .expect("the models lock should not be poisoned");
            byok_rescue_ids(&file, self.settings().model_auto_switch_to_byok)
        };
        if !candidates.is_empty() {
            for id in candidates {
                let resolved = match self.resolved_profile(&id) {
                    Ok(resolved) => resolved,
                    Err(why) => {
                        eprintln!("(jeeves) BYOK rescue profile skipped: {why}");
                        continue;
                    }
                };
                let key = identity(&resolved);
                if seen.contains(&key) {
                    continue;
                }
                seen.push(key);
                targets.push((id, resolved, true));
            }
        }
        targets
    }

    /// Resolve the concrete profile for a tier. Each profile is resolved once — the provider client
    /// holds the connection pool; rebuilding it every turn is wasteful; when a profile is edited/deleted the whole table is invalidated (see `reapply`).
    pub(crate) fn resolved_profile(&self, profile_id: &str) -> Result<Resolved, String> {
        if let Some(hit) = self
            .host
            .route_cache
            .lock()
            .expect("the route-cache lock should not be poisoned")
            .get(profile_id)
        {
            return Ok(hit.clone());
        }
        let file = self
            .host
            .models
            .read()
            .expect("the models lock should not be poisoned")
            .clone();
        let profile = jeeves_config::models::find(&file, profile_id)
            .ok_or_else(|| {
                format!("the routing table references '{profile_id}', which does not exist")
            })?
            .clone();
        let mut settings = self.settings();
        let home = settings.home.clone();
        {
            let mut store = self
                .host
                .secrets
                .lock()
                .expect("the secrets lock should not be poisoned");
            jeeves_config::models::apply_profile(&profile, &home, &mut *store, &mut settings);
        }
        let resolved = jeeves_provider::resolve_with(&settings, &self.host.catalog)
            .map_err(|why| format!("'{profile_id}' could not be resolved: {why}"))?;
        self.host
            .route_cache
            .lock()
            .expect("the route-cache lock should not be poisoned")
            .insert(profile_id.to_string(), resolved.clone());
        Ok(resolved)
    }
}

#[cfg(test)]
#[path = "route_tests.rs"]
mod route_tests;
