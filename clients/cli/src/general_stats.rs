//! Statistics for the `agent-general stats` command: Jeeves sessions plus
//! local Codex and Claude Code logs.
use agent_local::GeneralHost;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Default)]
pub struct Totals {
    sessions: HashSet<String>,
    calls: u64,
    input: u64,
    cached: u64,
    written: u64,
    output: u64,
    cost: f64,
    unpriced: u64,
}

struct UsageRow {
    calls: u64,
    input: u64,
    cached: u64,
    written: u64,
    output: u64,
    cost: Option<f64>,
}

impl Totals {
    fn add(&mut self, session: String, row: UsageRow) {
        self.sessions.insert(session);
        self.calls += row.calls;
        self.input += row.input;
        self.cached += row.cached;
        self.written += row.written;
        self.output += row.output;
        match row.cost {
            Some(value) => self.cost += value,
            None => self.unpriced += row.input,
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

fn jsonl(path: &Path) -> Vec<Value> {
    fs::read_to_string(path)
        .map(|text| {
            text.lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .collect()
        })
        .unwrap_or_default()
}

fn modified_ms(metadata: &fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_millis() as i64)
}

fn collect_codex(since: i64, groups: &mut BTreeMap<String, Totals>) {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let root = PathBuf::from(home).join(".codex").join("sessions");
    let mut stack = vec![root];
    let mut files = Vec::new();
    while let Some(directory) = stack.pop() {
        let Ok(entries) = fs::read_dir(directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(".jsonl"))
            {
                files.push(path);
            }
        }
    }
    for file in files {
        let Ok(metadata) = fs::metadata(&file) else {
            continue;
        };
        if modified_ms(&metadata) < since {
            continue;
        }
        let mut model: Option<String> = None;
        let mut total: Option<Value> = None;
        let mut calls = 0u64;
        for event in jsonl(&file) {
            let payload = &event["payload"];
            if event["type"] == "turn_context"
                && let Some(name) = payload["model"].as_str()
            {
                model = Some(name.to_owned());
            } else if event["type"] == "event_msg"
                && payload["type"] == "token_count"
                && payload["info"].is_object()
            {
                calls += 1;
                if payload["info"]["total_token_usage"].is_object() {
                    total = Some(payload["info"]["total_token_usage"].clone());
                }
            }
        }
        if let Some(total) = total {
            let key = format!("Codex · {}", model.as_deref().unwrap_or("unknown"));
            groups.entry(key).or_default().add(
                file.file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or("")
                    .to_owned(),
                UsageRow {
                    calls,
                    input: total["input_tokens"].as_u64().unwrap_or(0),
                    cached: total["cached_input_tokens"].as_u64().unwrap_or(0),
                    written: total["cache_write_input_tokens"].as_u64().unwrap_or(0),
                    output: total["output_tokens"].as_u64().unwrap_or(0),
                    cost: None,
                },
            );
        }
    }
}

fn collect_claude(since: i64, groups: &mut BTreeMap<String, Totals>) {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let root = PathBuf::from(home).join(".claude").join("projects");
    let Ok(projects) = fs::read_dir(root) else {
        return;
    };
    let mut files = Vec::new();
    for project in projects.flatten() {
        let Ok(entries) = fs::read_dir(project.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("jsonl") {
                files.push(path);
            }
        }
    }
    for file in files {
        let Ok(metadata) = fs::metadata(&file) else {
            continue;
        };
        if modified_ms(&metadata) < since {
            continue;
        }
        let mut seen: HashSet<(String, String)> = HashSet::new();
        for event in jsonl(&file) {
            if event["type"] != "assistant" {
                continue;
            }
            let message = &event["message"];
            let usage = &message["usage"];
            if !usage.is_object() {
                continue;
            }
            let key = (
                message["id"].as_str().unwrap_or("").to_owned(),
                event["requestId"].as_str().unwrap_or("").to_owned(),
            );
            if !seen.insert(key) {
                continue;
            }
            let read = usage["cache_read_input_tokens"].as_u64().unwrap_or(0);
            let written = usage["cache_creation_input_tokens"].as_u64().unwrap_or(0);
            let model = message["model"].as_str().unwrap_or("unknown");
            groups
                .entry(format!("Claude Code · {model}"))
                .or_default()
                .add(
                    file.file_stem()
                        .and_then(|name| name.to_str())
                        .unwrap_or("")
                        .to_owned(),
                    UsageRow {
                        calls: 1,
                        input: usage["input_tokens"].as_u64().unwrap_or(0) + read + written,
                        cached: read,
                        written,
                        output: usage["output_tokens"].as_u64().unwrap_or(0),
                        cost: None,
                    },
                );
        }
    }
}

pub async fn collect(host: &GeneralHost, days: f64) -> Result<BTreeMap<String, Totals>, String> {
    let since = now_ms() - (days * 86_400_000.0) as i64;
    let mut groups: BTreeMap<String, Totals> = BTreeMap::new();
    for meta in host.list_sessions().await? {
        if meta.updated_at as i64 / 1000 < since / 1000 {
            continue;
        }
        groups
            .entry(format!("Jeeves · {}", meta.model))
            .or_default()
            .add(
                meta.id,
                UsageRow {
                    calls: meta.model_calls,
                    input: meta.input_tokens,
                    cached: meta.cached_tokens,
                    written: 0,
                    output: meta.output_tokens,
                    cost: meta.cost_known.then_some(meta.cost_usd),
                },
            );
    }
    collect_codex(since, &mut groups);
    collect_claude(since, &mut groups);
    Ok(groups)
}

pub fn report(groups: &BTreeMap<String, Totals>, by_model: bool) -> Vec<String> {
    let mut merged: BTreeMap<String, Totals> = BTreeMap::new();
    for (key, totals) in groups {
        let name = if by_model {
            key.clone()
        } else {
            key.split(" · ").next().unwrap_or(key).to_owned()
        };
        let entry = merged.entry(name).or_default();
        entry.sessions.extend(totals.sessions.iter().cloned());
        entry.calls += totals.calls;
        entry.input += totals.input;
        entry.cached += totals.cached;
        entry.written += totals.written;
        entry.output += totals.output;
        entry.cost += totals.cost;
        entry.unpriced += totals.unpriced;
    }
    let width = merged
        .keys()
        .map(String::len)
        .chain(std::iter::once(8))
        .max()
        .unwrap_or(8);
    let mut rows = vec![format!(
        "{:<width$}  sessions   calls     input  cached    output  est. cost",
        "",
        width = width
    )];
    let mut items: Vec<_> = merged.into_iter().collect();
    items.sort_by_key(|(_, totals)| std::cmp::Reverse(totals.input));
    for (name, totals) in items {
        let cached = if totals.input > 0 {
            format!("{:.0}%", 100.0 * totals.cached as f64 / totals.input as f64)
        } else {
            "-".to_owned()
        };
        let cost = format!(
            "${:.2}{}",
            totals.cost,
            if totals.unpriced > 0 {
                " + unpriced"
            } else {
                ""
            }
        );
        rows.push(format!(
            "{name:<width$}  {:>8}  {:>6}  {:>7.2}M  {cached:>6}  {:>7.3}M  {cost}",
            totals.sessions.len(),
            totals.calls,
            totals.input as f64 / 1_000_000.0,
            totals.output as f64 / 1_000_000.0,
        ));
    }
    rows
}
