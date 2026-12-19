use super::*;

pub(super) fn models_for(host: &GeneralHost, config: &agent_local::GeneralConfig) -> Value {
    let config = &agent_local::apply_gateway_route(config);
    let mut models: Vec<String> = GeneralHost::known_models(config.provider)
        .iter()
        .map(|model| (*model).to_owned())
        .collect();
    if let Ok(text) = std::fs::read_to_string(host.general_dir().join("models.json"))
        && let Ok(cache) = serde_json::from_str::<Value>(&text)
        && cache["provider"].as_str() == Some(config.provider.as_str())
        && let Some(items) = cache["models"].as_array()
    {
        for item in items {
            if let Some(model) = item.as_str()
                && !models.iter().any(|known| known == model)
            {
                models.push(model.to_owned());
            }
        }
    }
    if !config.model.trim().is_empty() && !models.contains(&config.model) {
        models.insert(0, config.model.clone());
    }
    json!({
        "provider": config.provider.as_str(),
        "current": config.model,
        "models": models,
    })
}

pub(super) fn connection_name(config: &agent_local::GeneralConfig) -> String {
    match config.auth.as_str() {
        "chatgpt" => "ChatGPT sign-in".to_owned(),
        "copilot" => "GitHub Copilot".to_owned(),
        "google" => "Google Vertex AI".to_owned(),
        _ if config.provider == ProviderKind::Vertex => "Google Vertex AI".to_owned(),
        _ => format!("{} · {}", config.provider.as_str(), config.model),
    }
}

fn default_connection_model(provider: ProviderKind, auth: &str) -> &'static str {
    if auth == "copilot" {
        "gpt-4o"
    } else {
        provider.default_model()
    }
}

fn normalize_auth(auth: &str) -> &str {
    match auth {
        "auto" | "api_key" => "",
        other => other,
    }
}

fn connection_config(item: &Value) -> Result<agent_local::GeneralConfig, String> {
    let mut raw = item["config"].clone();
    let values = raw.as_object_mut().ok_or("config must be an object")?;
    // A missing model normally deserializes to the global GPT default, even for other protocols.
    if values.get("model").is_none_or(Value::is_null) {
        values.insert("model".into(), json!(""));
    }
    if let Some(effort) = values.remove("reasoning_effort").filter(|v| !v.is_null()) {
        values.insert("reasoning".into(), effort);
    }
    let mut config: agent_local::GeneralConfig = serde_json::from_value(raw)
        .map_err(|error| format!("invalid connection configuration: {error}"))?;
    config.auth = normalize_auth(&config.auth).to_owned();
    if config.model.trim().is_empty() {
        config.model = default_connection_model(config.provider, &config.auth).to_owned();
    }
    Ok(config)
}

fn validate_connection_config(config: &agent_local::GeneralConfig) -> Result<(), String> {
    if config.model.trim().is_empty() {
        return Err("model is required".to_owned());
    }
    if !matches!(config.reasoning.as_str(), "low" | "medium" | "high") {
        return Err("reasoning must be low, medium or high".to_owned());
    }
    if let Some(base) = config
        .api_base
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        && !(base.starts_with("https://")
            || base.starts_with("http://127.0.0.1")
            || base.starts_with("http://localhost"))
    {
        return Err("api_base must be an https URL or a loopback http URL".to_owned());
    }
    if let Some(env) = config
        .api_key_env
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        && (env.len() > 100
            || !env
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_uppercase() || ch == '_')
            || !env
                .chars()
                .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_'))
    {
        return Err("api_key_env must be an uppercase environment variable name".to_owned());
    }
    let expected = match config.auth.as_str() {
        "" | "none" => return Ok(()),
        "chatgpt" => ProviderKind::Gpt,
        "copilot" => ProviderKind::Chat,
        "google" => ProviderKind::Vertex,
        _ => return Err("Unknown authentication method.".to_owned()),
    };
    if config.provider != expected
        || config.api_base.is_some()
        || config.gateway.is_some()
        || config.api_key_env.is_some()
    {
        return Err(format!(
            "{} sign-in requires {} with the built-in endpoint and no API key or gateway.",
            config.auth,
            expected.as_str()
        ));
    }
    Ok(())
}

pub(super) fn credential_overview(
    host: &GeneralHost,
    config: &agent_local::GeneralConfig,
) -> Value {
    let (env, ready) = key_ready(host, config);
    if matches!(
        config.auth.as_str(),
        "chatgpt" | "copilot" | "google" | "none"
    ) {
        let source = match (config.auth.as_str(), ready) {
            ("none", _) => "none",
            (_, true) => "sign-in",
            _ => "",
        };
        return json!({"variable":"", "source":source, "ready":ready, "saved":false});
    }
    let saved = !env.is_empty() && host.saved_keys().iter().any(|name| name == &env);
    let source = if std::env::var(&env).is_ok_and(|key| !key.trim().is_empty()) {
        "environment"
    } else if saved {
        "saved"
    } else {
        ""
    };
    json!({"variable": env, "source": source, "ready": ready, "saved": saved})
}

fn stored_connections(host: &GeneralHost) -> (String, Vec<Value>) {
    let data = agent_local::general_state::read_value(
        &agent_local::general_state::connections_path(host.general_dir()),
    );
    let items = data["items"].as_array().cloned().unwrap_or_default();
    if items.is_empty() {
        let config = host.config();
        let value = serde_json::to_value(&config).unwrap_or_default();
        (
            "current".to_owned(),
            vec![json!({"id": "current", "name": connection_name(&config), "config": value})],
        )
    } else {
        (data["active"].as_str().unwrap_or("").to_owned(), items)
    }
}

pub(super) fn connections_overview(host: &GeneralHost) -> Value {
    let (active, items) = stored_connections(host);
    let rows: Vec<Value> = items
        .iter()
        .filter_map(|item| {
            let config = connection_config(item).ok()?;
            Some(json!({
                "id": item["id"].as_str().unwrap_or(""),
                "name": item["name"].as_str().unwrap_or(""),
                "config": item["config"],
                "credential": credential_overview(host, &config),
                "default_model": default_connection_model(config.provider, &config.auth),
                "metadata": GeneralHost::model_metadata(&config.model),
                "models": item.get("models").cloned().filter(Value::is_array),
            }))
        })
        .collect();
    let built_in = |id: &str, name: &str, provider: ProviderKind, auth: &str| {
        let mut config = json!({
            "provider": provider.as_str(), "auth": auth,
            "model": default_connection_model(provider, auth),
        });
        if auth == "api_key" {
            config["api_key_env"] = json!(provider.default_key_env());
        }
        json!({"id": id, "name": name, "config": config})
    };
    let presets = json!([
        {"id": "custom", "name": "Custom compatible service",
         "config": {"provider": "openai-chat", "auth": "api_key"}},
        built_in("copilot", "GitHub Copilot", ProviderKind::Chat, "copilot"),
        built_in("chatgpt", "ChatGPT sign-in", ProviderKind::Gpt, "chatgpt"),
        {"id": "ollama", "name": "Ollama (local)",
         "config": {"provider": "openai-chat", "api_base": "http://localhost:11434/v1", "auth": "none"}},
        {"id": "lmstudio", "name": "LM Studio (local)",
         "config": {"provider": "openai-chat", "api_base": "http://localhost:1234/v1", "auth": "none"}},
        built_in("openai", "OpenAI API key", ProviderKind::Gpt, "api_key"),
        built_in("anthropic", "Anthropic API key", ProviderKind::Anthropic, "api_key"),
        built_in("deepseek", "DeepSeek API key", ProviderKind::DeepSeek, "api_key"),
        built_in("vertex", "Google Vertex AI", ProviderKind::Vertex, "google")
    ]);
    json!({"active": active, "items": rows, "presets": presets})
}

pub(super) fn connection_by_id(host: &GeneralHost, id: &str) -> Option<agent_local::GeneralConfig> {
    let (_, items) = stored_connections(host);
    items
        .iter()
        .find(|item| item["id"].as_str() == Some(id))
        .and_then(|item| connection_config(item).ok())
}

pub(super) fn advanced_view(host: &GeneralHost) -> Value {
    let config = host.config();
    json!({
        "values": {
            "provider": config.provider.as_str(),
            "model": config.model,
            "api_base": config.api_base,
            "api_key_env": config.api_key_env,
            "auth": config.auth,
            "reasoning_effort": config.reasoning,
            "context_window": config.context_window,
            "compaction": config.compaction,
            "gateway": config.gateway,
        },
        "defaults": {
            "reasoning_effort": "medium",
            "models": {
                "openai-responses": ProviderKind::Gpt.default_model(),
                "deepseek": ProviderKind::DeepSeek.default_model(),
                "anthropic": ProviderKind::Anthropic.default_model(),
                "openai-chat": "",
                "vertex": ProviderKind::Vertex.default_model(),
            },
        },
        "providers": ["openai-responses", "deepseek", "anthropic", "openai-chat", "vertex"],
    })
}

pub(super) fn apply_advanced(host: &GeneralHost, body: &Value) -> Result<Value, String> {
    let values = body["values"]
        .as_object()
        .ok_or("values must be an object")?;
    let allowed = [
        "provider",
        "model",
        "api_base",
        "api_key_env",
        "auth",
        "reasoning_effort",
        "context_window",
        "compaction",
        "gateway",
        "request_extra",
        "bash_timeout_s",
        "retry_budget_s",
        "shell_environment_policy",
        "request_max_retries",
        "stream_max_retries",
        "unbounded_connection_retries",
        "stream_idle_timeout_ms",
        "max_output_tokens",
        "image_max_bytes",
        "model_options",
        "service_tier",
    ];
    for key in values.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("Unknown advanced setting {key}."));
        }
    }
    if serde_json::to_vec(&body["values"]).map_or(0, |bytes| bytes.len()) > 100_000 {
        return Err("Settings are too large.".to_owned());
    }
    let mut next = host.config();
    for (key, value) in values {
        match key.as_str() {
            "provider" => {
                if value.is_null() {
                    next.provider = ProviderKind::default();
                } else {
                    next.provider = ProviderKind::parse(value.as_str().unwrap_or(""))
                        .ok_or("Unknown provider.")?;
                }
            }
            "model" => {
                if let Some(model) = value.as_str().filter(|model| !model.trim().is_empty()) {
                    next.model = model.trim().to_owned();
                } else if value.is_null() {
                    next.model.clear();
                } else {
                    return Err("model must be a nonempty string or null.".to_owned());
                }
            }
            "api_base" => {
                if value.is_null() || value.as_str().is_some_and(|text| text.trim().is_empty()) {
                    next.api_base = None;
                } else {
                    let base = value
                        .as_str()
                        .ok_or("api_base must be a string or null.")?
                        .trim()
                        .to_owned();
                    if !(base.starts_with("https://")
                        || base.starts_with("http://127.0.0.1")
                        || base.starts_with("http://localhost"))
                    {
                        return Err(
                            "api_base must be an https URL or a loopback http URL.".to_owned()
                        );
                    }
                    next.api_base = Some(base);
                }
            }
            "api_key_env" => {
                if value.is_null() || value.as_str().is_some_and(|text| text.trim().is_empty()) {
                    next.api_key_env = None;
                } else {
                    let env = value
                        .as_str()
                        .ok_or("api_key_env must be a string or null.")?
                        .trim()
                        .to_owned();
                    if env.len() > 100
                        || !env
                            .chars()
                            .next()
                            .is_some_and(|ch| ch.is_ascii_uppercase() || ch == '_')
                        || !env
                            .chars()
                            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
                    {
                        return Err(
                            "api_key_env must be an uppercase environment variable name."
                                .to_owned(),
                        );
                    }
                    next.api_key_env = Some(env);
                }
            }
            "auth" => {
                if value.is_null() {
                    next.auth.clear();
                } else {
                    let auth = value.as_str().ok_or("auth must be a string or null.")?;
                    next.auth = normalize_auth(auth).to_owned();
                }
            }
            "reasoning_effort" => {
                if value.is_null() {
                    next.reasoning = "medium".to_owned();
                } else {
                    match value.as_str() {
                        Some("low" | "medium" | "high") => {
                            next.reasoning = value.as_str().unwrap_or("medium").to_owned()
                        }
                        _ => return Err("reasoning_effort must be low, medium or high.".to_owned()),
                    }
                }
            }
            "context_window" => {
                if value.is_null() {
                    next.context_window = None;
                } else {
                    let window = value
                        .as_u64()
                        .filter(|window| *window > 0 && *window <= 100_000_000)
                        .ok_or("context_window must be a positive integer or null.")?;
                    next.context_window = Some(window);
                }
            }
            "compaction" => {
                if value.is_null() {
                    next.compaction = None;
                } else {
                    let compaction: agent_local::CompactionConfig =
                        serde_json::from_value(value.clone())
                            .map_err(|_| "compaction must be an object with enabled/threshold_tokens/reserve_tokens.")?;
                    let invalid_base = compaction.reserve_tokens > 10_000_000
                        || compaction.keep_recent_tokens > 100_000_000
                        || compaction
                            .threshold_tokens
                            .is_some_and(|threshold| threshold == 0 || threshold > 100_000_000);
                    let invalid_overrides =
                        compaction.model_overrides.iter().any(|(key, value)| {
                            !key.contains('/')
                                || key.len() > 200
                                || value
                                    .reserve_tokens
                                    .is_some_and(|amount| amount > 10_000_000)
                                || value
                                    .keep_recent_tokens
                                    .is_some_and(|amount| amount > 100_000_000)
                                || value.threshold_tokens.is_some_and(|threshold| {
                                    threshold == 0 || threshold > 100_000_000
                                })
                        });
                    if invalid_base || invalid_overrides {
                        return Err("Invalid compaction token budget.".to_owned());
                    }
                    next.compaction = Some(compaction);
                }
            }
            "gateway" => {
                if value.is_null() {
                    next.gateway = None;
                } else {
                    let gateway: agent_local::GatewayConfig =
                        serde_json::from_value(value.clone()).map_err(|_| {
                            "gateway must be an object with api_base and optional api_key_env, anthropic_api_base, accounts."
                        })?;
                    let base = gateway.api_base.trim().trim_end_matches('/');
                    let valid_url = |text: &str| {
                        text.starts_with("https://")
                            || text.starts_with("http://127.0.0.1")
                            || text.starts_with("http://localhost")
                    };
                    if !valid_url(base) {
                        return Err(
                            "gateway api_base must be an https URL or a loopback http URL."
                                .to_owned(),
                        );
                    }
                    if let Some(anthropic) = gateway
                        .anthropic_api_base
                        .as_deref()
                        .map(str::trim)
                        .filter(|text| !text.is_empty())
                        && !valid_url(anthropic.trim_end_matches('/'))
                    {
                        return Err(
                            "gateway anthropic_api_base must be an https URL or a loopback http URL."
                                .to_owned(),
                        );
                    }
                    if let Some(env) = gateway
                        .api_key_env
                        .as_deref()
                        .map(str::trim)
                        .filter(|text| !text.is_empty())
                    {
                        let valid = env.len() <= 100
                            && env
                                .chars()
                                .next()
                                .is_some_and(|ch| ch.is_ascii_uppercase() || ch == '_')
                            && env.chars().all(|ch| {
                                ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_'
                            });
                        if !valid {
                            return Err(
                                "gateway api_key_env must be an uppercase environment variable name."
                                    .to_owned(),
                            );
                        }
                    }
                    if gateway.accounts.len() > 100
                        || gateway.accounts.iter().any(|(prefix, account)| {
                            prefix.is_empty()
                                || prefix.len() > 100
                                || account.trim().is_empty()
                                || account.len() > 120
                        })
                    {
                        return Err(
                            "gateway accounts must map short model prefixes to account names."
                                .to_owned(),
                        );
                    }
                    next.gateway = Some(gateway);
                }
            }
            _ => {}
        }
    }
    if next.model.is_empty() {
        next.model = default_connection_model(next.provider, &next.auth).to_owned();
    }
    validate_connection_config(&next)?;
    host.configure(|config| *config = next)
        .map_err(|error| error.to_string())?;
    Ok(advanced_view(host))
}

pub(super) fn handle_connection_post(host: &GeneralHost, body: &Value) -> Result<Value, String> {
    let action = body["operation"]
        .as_str()
        .or_else(|| body["action"].as_str())
        .unwrap_or("save");
    let (active, mut items) = stored_connections(host);
    let path = agent_local::general_state::connections_path(host.general_dir());
    let save = |active: &str, items: &[Value]| {
        agent_local::general_state::write_value(&path, &json!({"active": active, "items": items}))
    };
    let activate = |mut config: agent_local::GeneralConfig| {
        host.configure(|current| {
            // Theme and project scripts belong to the host, not a saved model connection.
            config.theme = std::mem::take(&mut current.theme);
            config.project_scripts = std::mem::take(&mut current.project_scripts);
            *current = config;
        })
        .map_err(|error| error.to_string())
    };
    match action {
        "save" => {
            let mut config = connection_config(body)?;
            validate_connection_config(&config)?;
            let name = body["name"].as_str().unwrap_or("").trim().to_owned();
            if name.is_empty() || name.chars().count() > 80 {
                return Err("A connection needs a name of up to 80 characters.".to_owned());
            }
            let id = body["id"]
                .as_str()
                .filter(|id| !id.trim().is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    let mut number = now_secs();
                    loop {
                        let candidate = format!("conn-{number:x}");
                        if !items.iter().any(|item| item["id"] == candidate) {
                            break candidate;
                        }
                        number += 1;
                    }
                });
            let previous = items
                .iter()
                .find(|item| item["id"].as_str() == Some(id.as_str()));
            if previous.is_none() && items.len() >= 100 {
                return Err("Too many saved connections.".to_owned());
            }
            let mut check_required = previous
                .and_then(|item| connection_config(item).ok())
                .is_none_or(|old| {
                    old.provider != config.provider
                        || old.model != config.model
                        || old.api_base != config.api_base
                        || old.api_key_env != config.api_key_env
                        || old.auth != config.auth
                        || json!(old.gateway) != json!(config.gateway)
                });
            let key = body["key"]
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty());
            let remove_key = body["remove_key"].as_bool().unwrap_or(false);
            if key.is_some() || remove_key {
                if !config.auth.is_empty() {
                    return Err("Only API key connections can change saved keys.".to_owned());
                }
                let env = agent_local::apply_gateway_route(&config)
                    .api_key_env
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| config.provider.default_key_env().to_owned());
                config.api_key_env = Some(env.clone());
                if remove_key {
                    host.remove_key(&env).map_err(|error| error.to_string())?;
                } else if let Some(key) = key {
                    host.save_key(&env, key)
                        .map_err(|error| error.to_string())?;
                }
                check_required = true;
            }
            let mut entry = json!({
                "id": id,
                "name": name,
                "config": serde_json::to_value(&config).unwrap_or_default(),
            });
            if let Some(previous) = previous
                && let Some(models) = previous.get("models").cloned()
            {
                entry["models"] = models;
            }
            if let Some(existing) = items
                .iter_mut()
                .find(|item| item["id"].as_str() == Some(id.as_str()))
            {
                *existing = entry;
            } else {
                items.push(entry);
            }
            let make_default = body["default"].as_bool().unwrap_or(false);
            let next_active = if make_default || id == active {
                activate(config)?;
                &id
            } else {
                &active
            };
            save(next_active, &items)?;
            Ok(
                json!({"id": id, "ok": true, "check_required": check_required, "active": next_active}),
            )
        }
        "activate" | "switch" => {
            let id = body["id"].as_str().unwrap_or("");
            let item = items
                .iter_mut()
                .find(|item| item["id"].as_str() == Some(id))
                .ok_or("Connection not found.")?;
            let mut config = connection_config(item)?;
            if let Some(model) = body["model"]
                .as_str()
                .filter(|model| !model.trim().is_empty())
            {
                config.model = model.trim().to_owned();
                item["config"]["model"] = json!(config.model);
            }
            validate_connection_config(&config)?;
            activate(config)?;
            save(id, &items)?;
            Ok(json!({"ok": true, "id": id, "active": id}))
        }
        "models" => {
            let id = body["id"].as_str().unwrap_or("");
            let models: Vec<Value> = body["models"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|value| json!(value.trim()))
                        .filter(|value| value.as_str().is_some_and(|text| !text.is_empty()))
                        .take(1000)
                        .collect()
                })
                .unwrap_or_default();
            if let Some(existing) = items
                .iter_mut()
                .find(|item| item["id"].as_str() == Some(id))
            {
                if models.is_empty() {
                    if let Some(map) = existing.as_object_mut() {
                        map.remove("models");
                    }
                } else {
                    existing["models"] = json!(models);
                }
            } else if id == "current" {
                let config = host.config();
                let mut entry = json!({
                    "id": "current",
                    "name": connection_name(&config),
                    "config": serde_json::to_value(&config).unwrap_or_default(),
                });
                if !models.is_empty() {
                    entry["models"] = json!(models);
                }
                items.push(entry);
            }
            save(&active, &items)?;
            Ok(json!({"id": id, "ok": true, "check_required": false}))
        }
        "remove" | "delete" => {
            let id = body["id"].as_str().unwrap_or("");
            if id == active {
                return Err(
                    "Choose another default connection before deleting this one.".to_owned(),
                );
            }
            let before = items.len();
            items.retain(|item| item["id"].as_str() != Some(id));
            if items.len() == before && id != "current" {
                return Err("Connection not found.".to_owned());
            }
            save(&active, &items)?;
            Ok(json!({"ok": true, "id": id, "active": active}))
        }
        other => Err(format!("Unknown connection operation {other}.")),
    }
}

static LIMITS_CACHE: OnceLock<Mutex<HashMap<String, (u64, Value)>>> = OnceLock::new();

pub(super) fn find_program(name: &str) -> Option<String> {
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    let mut places = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    if let Ok(home) = std::env::var("HOME") {
        places.insert(0, PathBuf::from(home).join(".local").join("bin"));
    }
    if name == "npm"
        && let Some(node) = find_program("node")
        && let Ok(real) = std::fs::canonicalize(&node)
        && let Some(parent) = real.parent()
    {
        places.insert(0, parent.to_path_buf());
    }
    for dir in places {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate.to_string_lossy().into_owned());
        }
    }
    None
}

async fn rpc_send(stdin: &mut tokio::process::ChildStdin, value: Value) -> Result<(), String> {
    let line = serde_json::to_string(&value).map_err(|error| error.to_string())?;
    stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|error| error.to_string())?;
    stdin
        .write_all(b"\n")
        .await
        .map_err(|error| error.to_string())?;
    stdin.flush().await.map_err(|error| error.to_string())
}

async fn rpc_wait(
    lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    id: u64,
) -> Result<Value, String> {
    while let Some(line) = lines.next_line().await.map_err(|error| error.to_string())? {
        if let Ok(value) = serde_json::from_str::<Value>(&line)
            && value.get("id").and_then(Value::as_u64) == Some(id)
        {
            return Ok(value);
        }
    }
    Err("the app server closed before it answered".to_owned())
}

async fn codex_limits() -> Value {
    let mut base = json!({
        "source": "Codex CLI",
        "install": "npm install -g @openai/codex",
        "login": "codex login",
    });
    let Some(codex) = find_program("codex") else {
        base["state"] = json!("missing");
        base["can_install"] = json!(find_program("npm").is_some());
        return base;
    };
    let exchange = async {
        let mut child = tokio::process::Command::new(&codex)
            .arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| error.to_string())?;
        let mut stdin = child.stdin.take().ok_or("stdin unavailable")?;
        let stdout = child.stdout.take().ok_or("stdout unavailable")?;
        let mut lines = BufReader::new(stdout).lines();
        rpc_send(
            &mut stdin,
            json!({
                "id": 0,
                "method": "initialize",
                "params": {"clientInfo": {
                    "name": "jeeves-general",
                    "title": "Jeeves General",
                    "version": env!("CARGO_PKG_VERSION"),
                }},
            }),
        )
        .await?;
        rpc_wait(&mut lines, 0).await?;
        rpc_send(&mut stdin, json!({"method": "initialized"})).await?;
        rpc_send(
            &mut stdin,
            json!({"id": 1, "method": "account/read", "params": {"refreshToken": true}}),
        )
        .await?;
        rpc_wait(&mut lines, 1).await?;
        rpc_send(
            &mut stdin,
            json!({"id": 2, "method": "account/rateLimits/read"}),
        )
        .await?;
        let reply = rpc_wait(&mut lines, 2).await?;
        let _ = child.kill().await;
        Ok::<Value, String>(reply)
    };
    match tokio::time::timeout(Duration::from_secs(15), exchange).await {
        Err(_) => {
            base["state"] = json!("error");
            base["detail"] = json!("Codex app-server timed out.");
            base
        }
        Ok(Err(error)) => {
            base["state"] = json!("error");
            base["detail"] = json!(error.chars().take(200).collect::<String>());
            base
        }
        Ok(Ok(reply)) => {
            if let Some(error) = reply.get("error").filter(|error| !error.is_null()) {
                let message = error["message"].as_str().unwrap_or("").to_owned();
                let lower = message.to_lowercase();
                let signed_out = ["401", "unauthorized", "not logged in", "auth"]
                    .iter()
                    .any(|needle| lower.contains(needle));
                base["state"] = json!(if signed_out { "signed_out" } else { "error" });
                base["detail"] = json!(
                    message
                        .lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(200)
                        .collect::<String>()
                );
                return base;
            }
            let result = &reply["result"];
            let snapshot = result
                .get("rateLimitsByLimitId")
                .and_then(|limits| limits.get("codex"))
                .or_else(|| result.get("rateLimits"))
                .cloned()
                .unwrap_or_else(|| json!({}));
            let mut windows = Vec::new();
            for key in ["primary", "secondary"] {
                let window = &snapshot[key];
                let Some(used) = window["usedPercent"].as_f64() else {
                    continue;
                };
                windows.push(json!({
                    "id": key,
                    "used_percent": used.clamp(0.0, 100.0),
                    "minutes": window["windowDurationMins"].as_f64().filter(|value| *value > 0.0).map(|value| value as i64),
                    "resets_at": window["resetsAt"].as_f64().filter(|value| *value > 0.0),
                }));
            }
            if windows.is_empty() {
                base["state"] = json!("error");
                base["detail"] = json!("Codex returned no limits for this account.");
            } else {
                base["state"] = json!("ok");
                base["plan"] = json!(snapshot["planType"].as_str().unwrap_or(""));
                base["windows"] = json!(windows);
            }
            base
        }
    }
}

pub(super) async fn limits_read(service: &str, fresh: bool) -> Result<Value, String> {
    if service != "chatgpt" {
        return Err("That service has no local limits reader.".to_owned());
    }
    let cache = LIMITS_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if !fresh
        && let Ok(map) = cache.lock()
        && let Some((checked, value)) = map.get(service)
        && now_secs().saturating_sub(*checked) < 60
    {
        return Ok(value.clone());
    }
    let mut value = codex_limits().await;
    let now = now_secs();
    if let Some(object) = value.as_object_mut() {
        object.insert("checked".to_owned(), json!(now));
    }
    if let Ok(mut map) = cache.lock() {
        map.insert(service.to_owned(), (now, value.clone()));
    }
    Ok(value)
}

pub(super) async fn limits_install(service: &str) -> Result<Value, String> {
    if service != "chatgpt" {
        return Err("Nothing to install for this service.".to_owned());
    }
    let Some(npm) = find_program("npm") else {
        return Ok(json!({
            "ok": false,
            "detail": "npm was not found. Install Node.js first, then try again.",
        }));
    };
    let child = tokio::process::Command::new(npm)
        .args(["install", "-g", "@openai/codex"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| error.to_string())?;
    let outcome = tokio::time::timeout(Duration::from_secs(300), child.wait_with_output()).await;
    let cache = LIMITS_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut map) = cache.lock() {
        map.remove(service);
    }
    match outcome {
        Err(_) => Ok(json!({"ok": false, "detail": "The installation did not finish in time."})),
        Ok(Err(error)) => Ok(json!({"ok": false, "detail": error.to_string()})),
        Ok(Ok(output)) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let tail: Vec<&str> = text.trim().lines().rev().take(6).collect();
            let detail = tail.into_iter().rev().collect::<Vec<_>>().join("\n");
            Ok(json!({
                "ok": output.status.success() && find_program("codex").is_some(),
                "detail": detail.chars().take(600).collect::<String>(),
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_round_trip_without_switching_the_default_until_activated() {
        let home = tempfile::tempdir().unwrap();
        let host = GeneralHost::open(home.path()).unwrap();
        host.configure(|config| {
            config.model = "original".into();
            config.theme = "light".into();
            config.project_scripts.insert("workspace".into(), vec![]);
        })
        .unwrap();
        let overview = connections_overview(&host);
        let presets = overview["presets"].as_array().unwrap();
        let mut ids = Vec::new();
        for (service, provider, auth, model) in [
            ("copilot", "openai-chat", "copilot", "gpt-4o"),
            ("chatgpt", "openai-responses", "chatgpt", "gpt-6.2-sol"),
            ("vertex", "vertex", "google", "gemini-2.5-pro"),
            ("deepseek", "deepseek", "", "deepseek-chat"),
            ("anthropic", "anthropic", "", "claude-sonnet-4-6"),
            ("openai", "openai-responses", "", "gpt-6.2-sol"),
        ] {
            let preset = presets.iter().find(|p| p["id"] == service).unwrap();
            let saved = handle_connection_post(
                &host,
                &json!({"name":preset["name"], "config":preset["config"], "default":false}),
            )
            .unwrap();
            assert_eq!(saved["active"], "current");
            assert_eq!(host.config().model, "original");
            let id = saved["id"].as_str().unwrap();
            assert!(!ids.iter().any(|(previous, _)| previous == id));
            let config = connection_by_id(&host, id).unwrap();
            assert_eq!(config.provider.as_str(), provider);
            assert_eq!(config.auth, auth);
            assert_eq!(config.model, model);
            if !auth.is_empty() {
                assert!(config.api_base.is_none() && config.api_key_env.is_none());
            } else {
                assert_eq!(
                    config.api_key_env.as_deref(),
                    Some(config.provider.default_key_env())
                );
            }
            ids.push((id.to_owned(), model));
        }
        ids.push(("current".into(), "original"));
        for (id, model) in ids {
            handle_connection_post(&host, &json!({"operation":"activate", "id":id})).unwrap();
            let restarted = GeneralHost::open(home.path()).unwrap();
            assert_eq!(connections_overview(&restarted)["active"], id);
            assert_eq!(restarted.config().model, model);
            assert_eq!(restarted.config().theme, "light");
            assert!(restarted.config().project_scripts.contains_key("workspace"));
        }
    }

    #[test]
    fn saved_api_key_and_account_sign_in_stay_separate_on_restart() {
        let home = tempfile::tempdir().unwrap();
        let host = GeneralHost::open(home.path()).unwrap();
        let mut body = json!({
            "name": "OpenAI", "config": {"provider":"openai-responses","auth":"api_key"},
            "key":"test-only", "default":true
        });
        let saved = handle_connection_post(&host, &body).unwrap();
        let account = handle_connection_post(
            &host,
            &json!({"name":"GitHub", "config":{"provider":"openai-chat", "auth":"copilot", "model":null}}),
        )
        .unwrap();
        let restarted = GeneralHost::open(home.path()).unwrap();
        let overview = connections_overview(&restarted);
        assert_eq!(overview["active"], saved["id"]);
        assert!(!overview.to_string().contains("test-only"));
        let row = overview["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == account["id"])
            .unwrap();
        assert_eq!(row["config"]["model"], "gpt-4o");
        assert_eq!(row["credential"]["saved"], false);
        assert_eq!(row["credential"]["ready"], false);
        assert_eq!(row["credential"]["source"], "");
        let mut credentials: Value =
            serde_json::from_slice(&std::fs::read(restarted.auth_path()).unwrap()).unwrap();
        credentials["accounts"] = json!({"copilot":{"github_token":"offline-fixture"}});
        std::fs::write(restarted.auth_path(), credentials.to_string()).unwrap();
        let mut edited = row.clone();
        edited["config"]["model"] = json!("copilot-custom");
        edited["config"]["reasoning_effort"] = json!("high");
        edited["default"] = json!(true);
        handle_connection_post(&restarted, &edited).unwrap();
        let edited_host = GeneralHost::open(home.path()).unwrap();
        let config = edited_host.config();
        assert_eq!(config.model, "copilot-custom");
        assert_eq!(config.reasoning, "high");
        assert_eq!(config.auth, "copilot");
        let credential = credential_overview(&edited_host, &config);
        assert_eq!(credential["ready"], true);
        assert_eq!(credential["source"], "sign-in");
        assert_eq!(credential["saved"], false);
        assert!(
            !connections_overview(&edited_host)
                .to_string()
                .contains("offline-fixture")
        );
        body["id"] = saved["id"].clone();
        body["key"] = Value::Null;
        body["remove_key"] = json!(true);
        body["default"] = json!(false);
        assert!(edited_host.saved_keys().contains(&"OPENAI_API_KEY".into()));
        handle_connection_post(&edited_host, &body).unwrap();
        assert!(edited_host.saved_keys().is_empty());
        assert_eq!(edited_host.config().auth, "copilot");
        assert!(edited_host.account_ready("copilot"));
    }

    #[test]
    fn account_auth_rejects_custom_routes_and_key_changes_before_writing() {
        let home = tempfile::tempdir().unwrap();
        let host = GeneralHost::open(home.path()).unwrap();
        for (auth, provider) in [
            ("chatgpt", "openai-responses"),
            ("copilot", "openai-chat"),
            ("google", "vertex"),
        ] {
            for (name, value) in [
                ("provider", json!("deepseek")),
                ("api_base", json!("https://example.org/v1")),
                ("gateway", json!({"api_base":"https://example.org/v1"})),
                ("api_key_env", json!("OPENAI_API_KEY")),
            ] {
                let mut config = json!({"provider":provider, "auth":auth});
                config[name] = value;
                let body = json!({"name":"Test", "config":config, "default":true});
                assert!(handle_connection_post(&host, &body).is_err());
                assert!(apply_advanced(&host, &json!({"values":config})).is_err());
            }
            let body = json!({"name":"Test", "config":{"provider":provider, "auth":auth}, "key":"example"});
            assert!(handle_connection_post(&host, &body).is_err());
        }
        assert!(host.config().auth.is_empty());
        assert!(!host.auth_path().exists());
        assert!(!agent_local::general_state::connections_path(host.general_dir()).exists());
    }
}
