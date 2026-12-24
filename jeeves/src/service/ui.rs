use super::*;

pub(super) fn list_workspace(root: &Path) -> Vec<String> {
    const MAX_FILES: usize = 20_000;
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if out.len() >= MAX_FILES || depth > 8 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut items: Vec<_> = entries.flatten().collect();
        items.sort_by_key(|entry| entry.file_name());
        let mut subdirs = Vec::new();
        for entry in items {
            if out.len() >= MAX_FILES {
                break;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || matches!(name.as_str(), "node_modules" | "target") {
                continue;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let relative = path.strip_prefix(root).unwrap_or(&path);
            if kind.is_dir() {
                out.push(format!("{}/", relative.to_string_lossy()));
                subdirs.push((path, depth + 1));
            } else if kind.is_file() {
                out.push(relative.to_string_lossy().into_owned());
            }
        }
        for dir in subdirs.into_iter().rev() {
            stack.push(dir);
        }
    }
    out
}

pub(super) fn key_ready(host: &GeneralHost, config: &crate::GeneralConfig) -> (String, bool) {
    match config.auth.as_str() {
        "none" => return (String::new(), true),
        "chatgpt" | "copilot" => return (String::new(), host.account_ready(&config.auth)),
        "google" => return (String::new(), host.account_ready("vertex")),
        _ => {}
    }
    let env_name = config.key_env();
    if env_name.is_empty() {
        return (String::new(), false);
    }
    let ready = std::env::var(&env_name)
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
        || host.saved_keys().iter().any(|name| name == &env_name);
    (env_name, ready)
}

pub(super) fn ui_changes_payload(mut value: Value) -> Value {
    let mut stats: HashMap<String, (u64, u64, bool)> = HashMap::new();
    let mut current = None;
    let mut hunk = false;
    for line in value["patch"].as_str().unwrap_or("").lines() {
        if let Some(header) = line.strip_prefix("diff --git ") {
            hunk = false;
            current = header.strip_prefix("a/").and_then(|names| {
                let (path, _) = names.split_once(" b/")?;
                Some(stats.entry(path.to_owned()).or_default())
            });
        } else if let Some(entry) = current.as_deref_mut() {
            if line.starts_with("@@ ") {
                hunk = true;
            } else if line.starts_with("Binary files ") {
                entry.2 = true;
            } else if hunk && line.starts_with('+') {
                entry.0 += 1;
            } else if hunk && line.starts_with('-') {
                entry.1 += 1;
            }
        }
    }
    if let Some(files) = value["files"].as_array_mut() {
        for file in files {
            let path = file["path"].as_str().unwrap_or("").to_owned();
            let raw_status = file["status"].as_str().unwrap_or("M").to_owned();
            let status = if raw_status.starts_with('R') || raw_status.starts_with('C') {
                "M".to_owned()
            } else {
                raw_status
                    .chars()
                    .next()
                    .map(|ch| ch.to_string())
                    .unwrap_or_else(|| "M".to_owned())
            };
            let (added, deleted, binary) = stats.get(&path).copied().unwrap_or((0, 0, false));
            file["status"] = json!(status);
            file["added"] = json!(added);
            file["deleted"] = json!(deleted);
            file["binary"] = json!(binary);
        }
    }
    if let Some(label) = value["label"].as_str() {
        let clipped: String = label.chars().take(200).collect();
        value["label"] = json!(clipped);
    }
    value
}

pub(super) fn stable_hash(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub(super) fn service_label(config: &crate::GeneralConfig) -> &'static str {
    if matches!(config.auth.as_str(), "chatgpt") {
        return "ChatGPT plan";
    }
    if config.auth == "copilot" {
        return "GitHub Copilot";
    }
    match config.provider {
        ProviderKind::Gpt => "OpenAI API",
        ProviderKind::DeepSeek => "DeepSeek API",
        ProviderKind::Anthropic => "Anthropic API",
        ProviderKind::Chat => "OpenAI-compatible API",
        ProviderKind::Vertex => "Google Vertex AI",
    }
}

pub(super) async fn ui_models_reply(
    host: &GeneralHost,
    config: &crate::GeneralConfig,
    sync: Option<bool>,
) -> Value {
    let routed = crate::apply_gateway_route(config);
    let scope = ui_scope(host, &routed);
    let plan = config.auth == "chatgpt";
    let deepseek = routed.provider == ProviderKind::DeepSeek && key_ready(host, &routed).1;
    let stale = !host.model_catalog(&routed).fresh();
    let warning = match sync {
        Some(force) if plan && (force || host.account_ready("chatgpt")) => {
            host.sync_plan(config, force).await.err()
        }
        Some(force) if deepseek && (force || stale) => host.discover_models_for(config).await.err(),
        _ => None,
    };
    let catalog = host.model_catalog(&routed);
    let mut efforts = BTreeMap::new();
    let mut labels = BTreeMap::new();
    let mut defaults = BTreeMap::new();
    let mut metadata = BTreeMap::new();
    for model in &catalog.models {
        efforts.insert(&model.slug, &model.efforts);
        if !model.display_name.is_empty() {
            labels.insert(&model.slug, &model.display_name);
        }
        defaults.insert(&model.slug, &model.default);
        if sync.is_some() {
            metadata.insert(&model.slug, model.metadata());
        }
    }
    let mut reply = json!({
        "provider":routed.provider.as_str(), "current":routed.model,
        "models":catalog.ids(), "efforts":efforts, "labels":labels, "defaults":defaults,
        "models_scope":scope
    });
    if sync.is_some() {
        reply["metadata"] = json!(metadata);
    }
    if plan || deepseek {
        reply["catalog"] = json!(if catalog.discovered() && plan {
            "chatgpt"
        } else {
            "local"
        });
        reply["refresh_needed"] =
            json!(sync.is_none() && stale && ((plan && host.account_ready("chatgpt")) || deepseek));
        reply["warning"] = json!(warning);
    }
    reply
}

pub(super) fn ui_settings_payload(host: &GeneralHost, cwd: Option<&str>) -> Value {
    let settings = host.settings();
    let config = host.config();
    let (env_name, _) = key_ready(host, &config);
    let saved = host.saved_keys();
    let mut credentials = Vec::new();
    for (id, label) in [
        ("chatgpt", "ChatGPT"),
        ("copilot", "GitHub Copilot"),
        ("vertex", "Google Vertex AI"),
    ] {
        let ready = host.account_ready(id);
        credentials.push(json!({
            "id": id, "label": label, "name": label, "present": ready,
            "source": if ready { "sign-in" } else { "" },
            "detail": host.account_summary(id).unwrap_or_default(),
            "primary": id == "chatgpt",
        }));
    }
    for key_name in &saved {
        credentials.push(json!({
            "id": key_name,
            "label": key_name,
            "name": key_name,
            "present": true,
            "source": "saved",
            "detail": key_name,
            "primary": false,
        }));
    }
    if !env_name.is_empty()
        && std::env::var(&env_name).is_ok_and(|value| !value.trim().is_empty())
        && !saved.iter().any(|name| name == &env_name)
    {
        credentials.push(json!({
            "id": env_name,
            "label": env_name,
            "name": env_name,
            "present": true,
            "source": "environment",
            "detail": env_name,
            "primary": false,
        }));
    }
    let mcp: Vec<Value> = host
        .mcp_list()
        .unwrap_or_default()
        .into_iter()
        .map(|(name, server)| {
            let kind = if server.url.is_some() {
                "url"
            } else {
                "command"
            };
            let target = if let Some(url) = server.url.as_deref() {
                url.to_owned()
            } else {
                let mut line = server.command.clone().unwrap_or_default();
                for arg in &server.args {
                    line.push(' ');
                    line.push_str(arg);
                }
                line
            };
            json!({"name": name, "target": target, "kind": kind})
        })
        .collect();
    let mut skills = Vec::new();
    if let Some(cwd) = cwd.filter(|value| !value.trim().is_empty()) {
        for item in project_skills(Path::new(cwd)) {
            if item["kind"] == "skill"
                && item["path"]
                    .as_str()
                    .is_some_and(|path| host.project_file_approved(Path::new(cwd), Path::new(path)))
            {
                skills.push(json!({
                    "name": item["name"],
                    "description": "",
                    "path": item["path"],
                    "model_invocation": true,
                }));
            }
        }
    }
    let home_agents = host.home().join("AGENTS.md");
    let instructions = home_agents
        .is_file()
        .then(|| home_agents.to_string_lossy().into_owned());
    let current = if matches!(config.auth.as_str(), "chatgpt" | "copilot") {
        config.auth.as_str()
    } else {
        match config.provider {
            ProviderKind::Gpt => "openai",
            ProviderKind::Anthropic => "anthropic",
            ProviderKind::DeepSeek => "deepseek",
            ProviderKind::Vertex => "vertex",
            ProviderKind::Chat => "custom",
        }
    };
    json!({
        "credentials": credentials,
        "provider": config.provider.as_str(),
        "model": config.model,
        "current": current,
        "gateway": config.gateway.is_some(),
        "api_base": config.api_base,
        "connection_name": connection_name(&config),
        "connection_credential": credential_overview(host, &config),
        "values": settings.value(),
        "allow_rules": host.allow_rules(),
        "mcp": mcp,
        "skills": skills,
        "instructions": instructions,
        "home": host.home().to_string_lossy(),
        "version": env!("CARGO_PKG_VERSION"),
        "paths": {
            "config": host.general_dir().join("config.json").to_string_lossy(),
            "sessions": host.general_dir().to_string_lossy(),
        },
    })
}

pub(super) fn ui_row(host: &GeneralHost, meta: &crate::SessionMeta) -> Value {
    let project_path = session_project_path(meta);
    let project = if project_path.trim().is_empty() {
        "No project".to_owned()
    } else {
        Path::new(&project_path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| project_path.clone())
    };
    let updated = meta.updated_at / 1000;
    json!({
        "id": meta.id,
        "title": meta.title,
        "updated": updated,
        "asked": updated,
        "project": project,
        "branch": meta.worktree.as_ref().map(|worktree| worktree.branch.clone()).unwrap_or_default(),
        "calls": meta.model_calls,
        "busy": host.is_busy(&meta.id),
        "pinned": meta.pinned,
        "archived": meta.archived,
    })
}

pub(super) fn copy_recursive(source: &Path, target: &Path) -> Result<(), String> {
    struct Budget {
        entries: usize,
        bytes: u64,
    }
    fn copy(source: &Path, target: &Path, depth: usize, budget: &mut Budget) -> Result<(), String> {
        const MAX_DEPTH: usize = 64;
        const MAX_ENTRIES: usize = 200_000;
        const MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;
        if depth > MAX_DEPTH {
            return Err("The folder tree is too deep to copy.".into());
        }
        let meta = std::fs::symlink_metadata(source).map_err(|error| error.to_string())?;
        if meta.file_type().is_symlink() {
            return Ok(());
        }
        budget.entries = budget.entries.saturating_add(1);
        if budget.entries > MAX_ENTRIES {
            return Err("The folder contains too many entries to copy.".into());
        }
        if meta.is_dir() {
            std::fs::create_dir_all(target).map_err(|error| error.to_string())?;
            for entry in std::fs::read_dir(source).map_err(|error| error.to_string())? {
                let entry = entry.map_err(|error| error.to_string())?;
                if entry.file_name() == ".git" {
                    continue;
                }
                copy(
                    &entry.path(),
                    &target.join(entry.file_name()),
                    depth + 1,
                    budget,
                )?;
            }
        } else if meta.is_file() {
            budget.bytes = budget.bytes.saturating_add(meta.len());
            if budget.bytes > MAX_BYTES {
                return Err("The folder is too large to copy.".into());
            }
            std::fs::copy(source, target).map_err(|error| error.to_string())?;
        }
        Ok(())
    }
    copy(
        source,
        target,
        0,
        &mut Budget {
            entries: 0,
            bytes: 0,
        },
    )
}
