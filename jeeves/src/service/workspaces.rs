use super::*;
use std::time::UNIX_EPOCH;

pub(super) fn canonical_path_string(raw: &str) -> String {
    std::fs::canonicalize(raw)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| raw.to_owned())
}

pub(super) async fn overview(host: &GeneralHost, active_cwd: Option<&str>) -> Value {
    let sessions = host.list_sessions().await.unwrap_or_default();
    let prefs = host.workspace_prefs();
    let settings = host.settings();
    let config = host.config();
    if config.auth == "chatgpt" {
        host.refresh_chatgpt_status().await;
    }
    let home = host.home().to_string_lossy().into_owned();
    let active = active_cwd
        .filter(|value| !value.trim().is_empty())
        .map(canonical_path_string);
    let hidden: Vec<String> = prefs
        .hidden
        .iter()
        .map(|path| canonical_path_string(path))
        .collect();
    let added: Vec<String> = prefs
        .pinned
        .iter()
        .map(|path| canonical_path_string(path))
        .collect();
    let mut archived_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut groups: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut no_project: Vec<Value> = Vec::new();
    let mut pinned_rows: Vec<Value> = Vec::new();
    for meta in &sessions {
        let folder = canonical_path_string(&session_project_path(meta));
        let row = ui_row(host, meta);
        if meta.archived {
            *archived_counts.entry(folder).or_default() += 1;
            continue;
        }
        if meta.pinned {
            pinned_rows.push(row.clone());
        }
        if folder.is_empty() || meta.cwd.trim().is_empty() {
            no_project.push(row);
        } else {
            groups.entry(folder).or_default().push(row);
        }
    }
    let sort_rows = |rows: &mut Vec<Value>| {
        rows.sort_by(|a, b| {
            let pa = a["pinned"].as_bool().unwrap_or(false);
            let pb = b["pinned"].as_bool().unwrap_or(false);
            pb.cmp(&pa).then_with(|| {
                b["updated"]
                    .as_u64()
                    .unwrap_or(0)
                    .cmp(&a["updated"].as_u64().unwrap_or(0))
            })
        });
    };
    sort_rows(&mut no_project);
    pinned_rows.sort_by(|a, b| {
        b["updated"]
            .as_u64()
            .unwrap_or(0)
            .cmp(&a["updated"].as_u64().unwrap_or(0))
    });
    let mut paths: BTreeMap<String, ()> = groups.keys().map(|path| (path.clone(), ())).collect();
    for path in &added {
        paths.insert(path.clone(), ());
    }
    if let Some(active) = &active {
        paths.insert(active.clone(), ());
    }
    let archived_no_project = archived_counts.get("").copied().unwrap_or(0);
    let mut projects: Vec<Value> = Vec::new();
    for (path, _) in paths {
        if hidden.iter().any(|item| item == &path) && active.as_deref() != Some(path.as_str()) {
            continue;
        }
        let folder = Path::new(&path);
        let mut rows = groups.remove(&path).unwrap_or_default();
        sort_rows(&mut rows);
        let missing = !folder.is_dir();
        if missing && active.as_deref() != Some(path.as_str()) && !added.contains(&path) {
            continue;
        }
        let name = folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        let updated = rows
            .iter()
            .filter_map(|row| row["updated"].as_u64())
            .max()
            .unwrap_or(0);
        let count = rows.len();
        projects.push(json!({
            "path": path,
            "name": name,
            "missing": missing,
            "sessions": rows,
            "count": count,
            "archived": archived_counts.get(&path).copied().unwrap_or(0),
            "updated_at": updated,
        }));
    }
    projects.sort_by(|a, b| {
        let ha = a["sessions"]
            .as_array()
            .is_some_and(|items| !items.is_empty());
        let hb = b["sessions"]
            .as_array()
            .is_some_and(|items| !items.is_empty());
        hb.cmp(&ha).then_with(|| {
            b["updated_at"]
                .as_u64()
                .unwrap_or(0)
                .cmp(&a["updated_at"].as_u64().unwrap_or(0))
        })
    });
    let projects_total = projects.len();
    let active_sessions = active
        .as_deref()
        .and_then(|path| {
            projects
                .iter()
                .find(|project| project["path"] == json!(path))
                .and_then(|project| project["sessions"].clone().as_array().cloned())
        })
        .unwrap_or_else(|| {
            if active.is_none() {
                no_project.clone()
            } else {
                Vec::new()
            }
        });
    let trust = active
        .as_deref()
        .and_then(|path| host.project_trust(Path::new(path)));
    let trust_state = active
        .as_deref()
        .and_then(|path| host.project_trust_state(Path::new(path)))
        .map(|state| match state {
            crate::workbench::state::ProjectTrustState::Trusted => "trusted",
            crate::workbench::state::ProjectTrustState::Changed => "changed",
            crate::workbench::state::ProjectTrustState::Denied => "denied",
        });
    let project_name = active.as_deref().map(|path| {
        Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_owned())
    });
    let project_key = active.as_deref().and_then(|path| {
        git_root_for(Path::new(path))
            .ok()
            .map(|root| root.to_string_lossy().into_owned())
            .or_else(|| Some(path.to_owned()))
    });
    let git = active
        .as_deref()
        .is_some_and(|path| git_root_for(Path::new(path)).is_ok());
    let (_, ready) = key_ready(host, &config);
    let scope = ui_scope(host, &config);
    let (efforts, reasoning) = host.model_selection(&config);
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "message_modes": ["steer", "queue"],
        "isolation_available": GeneralHost::isolation_available(),
        "container_available": GeneralHost::container_available(),
        "cwd": active,
        "no_project": {
            "path": null,
            "name": "No project",
            "missing": false,
            "sessions": no_project,
            "count": no_project.len(),
            "archived": archived_no_project,
        },
        "home": home,
        "sessions": active_sessions,
        "image_input_max": 20_000_000,
        "image_max_bytes": 4_000_000,
        "model": config.model,
        "reasoning_effort": reasoning,
        "models_scope": scope,
        "service": service_label(&config),
        "connection": "current",
        "connection_names": {},
        "projects": projects,
        "projects_total": projects_total,
        "pinned": pinned_rows,
        "decisions": sessions.iter().filter(|m|m.decision_id.is_some()).map(|m|json!({"id":m.id,"title":m.title,"cwd":m.cwd,"decision_id":m.decision_id})).collect::<Vec<_>>(),
        "trust": trust,
        "trust_state": trust_state,
        "project": project_key,
        "project_name": project_name,
        "efforts": efforts,
        "default_efforts": GeneralHost::default_efforts(),
        "theme": settings.web_theme,
        "show_thinking": settings.show_thinking,
        "ready": ready,
        "needs_reauthorization": credential_overview(host, &config)["needs_reauthorization"],
        "git": git,
        "archived_count": archived_counts.values().sum::<u64>(),
    })
}

pub(super) fn project_skills(cwd: &Path) -> Vec<Value> {
    let mut items = Vec::new();
    let Ok(cwd) = cwd.canonicalize() else {
        return items;
    };
    let in_project = |path: &Path| path.canonicalize().is_ok_and(|p| p.starts_with(&cwd));
    for name in ["AGENTS.override.md", "AGENTS.md"] {
        let path = cwd.join(name);
        if in_project(&path) && path.is_file() {
            items.push(
                json!({"kind": "instructions", "name": name, "path": path.to_string_lossy()}),
            );
            break;
        }
    }
    for (name, file) in GeneralHost::project_skill_paths(&cwd) {
        items.push(json!({"kind": "skill", "name": name, "path": file}));
    }
    for dir in [
        cwd.join(".jeeves").join("commands"),
        cwd.join(".agents").join("commands"),
    ] {
        if in_project(&dir)
            && let Ok(entries) = std::fs::read_dir(dir)
        {
            for entry in entries.flatten() {
                if in_project(&entry.path())
                    && entry.path().is_file()
                    && entry.path().extension().and_then(|ext| ext.to_str()) == Some("md")
                {
                    items.push(json!({"kind": "command", "name": entry.path().file_stem().unwrap_or_default().to_string_lossy(), "path": entry.path().to_string_lossy()}));
                }
            }
        }
    }
    items
}

pub(super) async fn ui_workbench_folder(
    host: &GeneralHost,
    session: Option<String>,
    folder: Option<String>,
) -> Result<PathBuf, String> {
    if let Some(session) = session.filter(|value| !value.trim().is_empty()) {
        let view = host.session(&session).await?;
        return Ok(PathBuf::from(view.meta.cwd));
    }
    if let Some(folder) = folder.filter(|value| !value.trim().is_empty()) {
        return Ok(PathBuf::from(folder));
    }
    Err("Choose a project first.".to_owned())
}

pub(super) fn ui_folder_browse(root: &str, raw_path: &str) -> Result<Value, String> {
    let base = std::fs::canonicalize(root).map_err(|error| error.to_string())?;
    let folder = if raw_path.trim().is_empty() || raw_path == "." {
        base.clone()
    } else {
        let path = PathBuf::from(raw_path);
        let joined = if path.is_absolute() {
            path
        } else {
            base.join(path)
        };
        std::fs::canonicalize(&joined).map_err(|error| error.to_string())?
    };
    if !folder.is_dir() || !folder.starts_with(&base) {
        return Err("Select a directory.".to_owned());
    }
    let mut rows = Vec::new();
    let mut cut = false;
    if let Ok(entries) = std::fs::read_dir(&folder) {
        let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort_by_key(|path| {
            let dir = path.is_dir();
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            (!dir, name)
        });
        for path in paths {
            if rows.len() >= 2000 {
                cut = true;
                break;
            }
            if path.file_name().is_some_and(|name| name == ".git") {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            rows.push(json!({
                "name": path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
                "path": path.to_string_lossy(),
                "directory": meta.is_dir(),
                "bytes": meta.len(),
                "modified": meta.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map(|duration| duration.as_secs()),
                "symlink": path.symlink_metadata().map(|meta| meta.file_type().is_symlink()).unwrap_or(false),
            }));
        }
    }
    Ok(json!({
        "root": base.to_string_lossy(),
        "folder": folder.to_string_lossy(),
        "items": rows,
        "cut": cut,
    }))
}

fn dir_inventory(root: &Path) -> (u64, u64, bool) {
    let mut size = 0u64;
    let mut count = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                size += meta.len();
                count += 1;
            }
            if count >= 200_000 {
                return (size, count, true);
            }
        }
    }
    (size, count, false)
}

pub(super) fn disk_free_bytes(path: &Path) -> u64 {
    let output = Command::new("df").arg("-k").arg(path).output().ok();
    output
        .and_then(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .nth(1)
                .and_then(|line| line.split_whitespace().nth(3).map(str::to_owned))
        })
        .and_then(|value| value.parse::<u64>().ok())
        .map_or(0, |kilobytes| kilobytes.saturating_mul(1024))
}

pub(super) async fn workspaces_overview(host: &GeneralHost) -> Value {
    let root = host.general_dir().join("workspaces");
    let sessions = host.list_sessions().await.unwrap_or_default();
    let trash = host.trash_list();
    let mut items = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&root) {
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir() && !path.is_symlink())
            .collect();
        paths.sort();
        for path in paths {
            let id = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let canonical = canonical_path_string(&path.to_string_lossy());
            let scan = path.clone();
            let (bytes, files, partial) = tokio::task::spawn_blocking(move || dir_inventory(&scan))
                .await
                .unwrap_or((0, 0, true));
            let mut owners = Vec::new();
            for meta in &sessions {
                if Path::new(&canonical_path_string(&meta.cwd)).starts_with(&canonical) {
                    owners.push(json!({"id": meta.id, "title": meta.title, "trash": false}));
                }
            }
            for item in &trash {
                if item["cwd"].as_str().is_some_and(|cwd| {
                    Path::new(&canonical_path_string(cwd)).starts_with(&canonical)
                }) {
                    owners.push(json!({
                        "id": item["id"],
                        "title": item["title"],
                        "trash": true,
                    }));
                }
            }
            items.push(json!({
                "id": id,
                "path": canonical,
                "bytes": bytes,
                "files": files,
                "partial": partial,
                "owners": owners,
            }));
        }
    }
    let home = host.home().to_path_buf();
    let free = tokio::task::spawn_blocking(move || disk_free_bytes(&home))
        .await
        .unwrap_or(0);
    json!({"items": items, "free": free})
}
