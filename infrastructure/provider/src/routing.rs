//! Model routing policy: tier selection, capability lines and fallback targets.
//!
//! Routing is a server-side policy, not a model capability. The model has no tool to change
//! models, and the person's active profile always wins. The host supplies only the slices the
//! policy needs; no `&Server` crosses this boundary.

use jeeves_config::{
    Settings,
    models::{self as cfg, ModelsFile, SecretStore},
    routes::{RouteFile, RouteMode, TIERS, load_routes},
};
use jeeves_protocol::{ErrorObject, codes};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use crate::{Resolved, catalog::Catalog, resolve_with, tokens};

const CLASSIFY_MIN_TOKENS: usize = 2_000;

/// The narrow host view required to resolve and select model profiles.
pub trait RoutingHost {
    fn settings(&self) -> Settings;
    fn models_snapshot(&self) -> ModelsFile;
    fn catalog(&self) -> &Arc<Catalog>;
    fn secrets(&self) -> &Arc<Mutex<SecretStore>>;
    fn route_cache(&self) -> &Arc<Mutex<HashMap<String, Resolved>>>;
}

pub fn needs_classify(estimated_tokens: usize, chat_window: u32) -> bool {
    let half = (chat_window as u64 / 2).max(1) as usize;
    estimated_tokens >= CLASSIFY_MIN_TOKENS && estimated_tokens < half
}

pub fn parse_tier_reply(text: &str) -> Option<&'static str> {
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

pub fn pick_tier(estimated_tokens: usize, chat_window: u32) -> &'static str {
    let half = (chat_window as u64 / 2).max(1) as usize;
    if estimated_tokens >= half {
        "reasoning"
    } else {
        "chat"
    }
}

pub fn clean_tier(raw: Option<&str>) -> Result<Option<String>, ErrorObject> {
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

pub fn profile_for_tier(routes: &RouteFile, tier: &str, active_id: Option<&str>) -> Option<String> {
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

async fn classify_tier(cheap: &Resolved, message: &str) -> Option<String> {
    use crate::{ContentBlock, CreateRequest, Message};

    const MAX_TOKENS: i32 = 256;
    let system = "Decide whether this user message needs deep reasoning (multi-step arithmetic, long chains of derivation, complex planning, code architecture design). Everyday Q&A, tool calls and rewriting all count as chat.\nReply with one word: reasoning or chat. Nothing else.";
    let response = cheap
        .client
        .create(CreateRequest {
            reasoning: Default::default(),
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

pub fn byok_rescue_ids(file: &ModelsFile, enabled: bool) -> Vec<String> {
    if !enabled {
        return Vec::new();
    }
    let active_is_platform = file
        .active
        .as_deref()
        .and_then(|id| cfg::find(file, id))
        .is_some_and(|p| p.origin == cfg::ModelOrigin::Platform);
    if !active_is_platform {
        return Vec::new();
    }
    file.profiles
        .iter()
        .filter(|p| p.origin != cfg::ModelOrigin::Platform && p.key_source.is_some())
        .map(|p| p.id.clone())
        .collect()
}

pub fn profile_id_for_line(file: &ModelsFile, line: &str) -> Option<String> {
    let active_is_platform = file
        .active
        .as_deref()
        .and_then(|id| cfg::find(file, id))
        .is_some_and(|p| p.origin == cfg::ModelOrigin::Platform);
    if !active_is_platform {
        return None;
    }
    file.profiles
        .iter()
        .find(|p| p.origin == cfg::ModelOrigin::Platform && p.line.as_str() == line)
        .map(|p| p.id.clone())
}

pub fn resolve_profile(host: &impl RoutingHost, profile_id: &str) -> Result<Resolved, String> {
    if let Some(hit) = host
        .route_cache()
        .lock()
        .expect("the route-cache lock should not be poisoned")
        .get(profile_id)
    {
        return Ok(hit.clone());
    }
    let file = host.models_snapshot();
    let profile = cfg::find(&file, profile_id)
        .ok_or_else(|| {
            format!("the routing table references '{profile_id}', which does not exist")
        })?
        .clone();
    let mut settings = host.settings();
    let home = settings.home.clone();
    {
        let mut store = host
            .secrets()
            .lock()
            .expect("the secrets lock should not be poisoned");
        cfg::apply_profile(&profile, &home, &mut *store, &mut settings);
    }
    let resolved = resolve_with(&settings, host.catalog())
        .map_err(|why| format!("'{profile_id}' could not be resolved: {why}"))?;
    host.route_cache()
        .lock()
        .expect("the route-cache lock should not be poisoned")
        .insert(profile_id.to_string(), resolved.clone());
    Ok(resolved)
}

pub fn resolved_for_line(
    host: &impl RoutingHost,
    base: Resolved,
    line: &str,
) -> (Resolved, Option<String>, Option<String>) {
    if line == "language" {
        return (base, None, None);
    }
    let chosen = profile_id_for_line(&host.models_snapshot(), line);
    let Some(id) = chosen else {
        return (base, None, None);
    };
    match resolve_profile(host, &id) {
        Ok(resolved) => (resolved, Some(format!("line:{line} → {id}")), Some(id)),
        Err(why) => {
            eprintln!("(jeeves) capability-line profile '{id}' unavailable: {why}");
            (base, None, None)
        }
    }
}

pub async fn resolved_for_turn(
    host: &impl RoutingHost,
    base: Resolved,
    classifier: &Resolved,
    message: &str,
    tier: Option<&str>,
) -> (Resolved, Option<String>, Option<String>) {
    let routes = load_routes(&host.settings().home);
    let active_id = host.models_snapshot().active;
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
        return match resolve_profile(host, &profile_id) {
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
    match resolve_profile(host, &profile_id) {
        Ok(resolved) => (
            resolved,
            Some(format!("auto:{tier} → {profile_id}")),
            Some(profile_id),
        ),
        Err(why) => (base, Some(format!("fallback: {why}")), None),
    }
}

pub fn fallback_targets(
    host: &impl RoutingHost,
    current: &Resolved,
) -> Vec<(String, Resolved, bool)> {
    let routes = load_routes(&host.settings().home);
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
        let resolved = match resolve_profile(host, &id) {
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
    let candidates = byok_rescue_ids(
        &host.models_snapshot(),
        host.settings().model_auto_switch_to_byok,
    );
    for id in candidates {
        let resolved = match resolve_profile(host, &id) {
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
    targets
}

#[cfg(test)]
#[path = "routing_tests.rs"]
mod routing_tests;
