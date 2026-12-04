//! Read approved read-only tools into a private or chat digest.
use crate::host::AssistantHost;
use anyhow::{Result, ensure};
use jeeves_protocol::DigestLayout;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Source {
    pub label: String,
    #[serde(flatten)]
    pub fetch: super::fetch::Fetch,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    pub layout: DigestLayout,
}

pub fn validate(sources: &[Source]) -> Result<()> {
    ensure!(
        (1..=8).contains(&sources.len()),
        "Choose one to eight sources"
    );
    for source in sources {
        ensure!(
            !source.label.trim().is_empty() && source.label.len() <= 96,
            "Each source needs a short label"
        );
    }
    Ok(())
}

pub fn preflight(server: &dyn AssistantHost, sources: &[Source]) -> Result<()> {
    for source in sources {
        super::fetch::validate(server, &source.fetch)?;
    }
    Ok(())
}

pub async fn render(
    server: &dyn AssistantHost,
    options: &Options,
    sources: &[Source],
    wake_key: &str,
) -> Result<String> {
    let mut sections = Vec::new();
    for source in sources {
        let record = super::fetch::read(server, wake_key, &source.fetch).await?;
        let items = record_items(&record);
        let items = if items.is_empty() {
            vec!["无匹配记录 / No matches".into()]
        } else {
            items
        };
        sections.push(match options.layout {
            DigestLayout::Paragraphs => format!("{} — {}", source.label, items.join(" · ")),
            DigestLayout::List => format!("{}\n- {}", source.label, items.join("\n- ")),
        });
    }
    Ok(sections.join("\n\n"))
}

fn record_items(record: &Value) -> Vec<String> {
    let render = |v: &Value| match v {
        Value::String(s) => plain(s, 160),
        _ => plain(&v.to_string(), 160),
    };
    let arrays: Vec<&Vec<Value>> = record
        .as_object()
        .into_iter()
        .flat_map(|map| map.values())
        .filter_map(Value::as_array)
        .take(1)
        .collect();
    if let Some(items) = arrays.first() {
        return items.iter().take(30).map(render).collect();
    }
    if let Some(map) = record.as_object() {
        return map
            .iter()
            .take(30)
            .map(|(k, v)| format!("{k}: {}", render(v)))
            .collect();
    }
    vec![render(record)]
}

pub use jeeves_personal_ops::records::plain;
