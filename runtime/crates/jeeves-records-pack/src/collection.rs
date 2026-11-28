use super::{Fetch, Predicate, plain, slug, verdict};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Window {
    field: String,
    lookback_seconds: u32,
}

impl Window {
    fn contains(&self, row: &Value, at: DateTime<Utc>) -> Result<bool> {
        let timestamp = row
            .get(&self.field)
            .and_then(Value::as_str)
            .with_context(|| format!("Source did not supply timestamp {}", self.field))?;
        let instant = DateTime::parse_from_rfc3339(timestamp)
            .with_context(|| format!("Invalid timestamp in {}", self.field))?
            .to_utc();
        let age = at.signed_duration_since(instant);
        Ok(age >= Duration::zero() && age < Duration::seconds(i64::from(self.lookback_seconds)))
    }
}

const MAX_SOURCES: usize = 3;
const MAX_ROWS: usize = 500;
const DISPLAY_ROWS: usize = 10;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Collection {
    pub sources: Vec<Source>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub label: String,
    pub read: Fetch,
    rows: String,
    #[serde(default)]
    all: Vec<Predicate>,
    include: Vec<String>,
    window: Option<Window>,
    #[serde(default, rename = "emptyIsGap")]
    empty_is_gap: bool,
}

pub fn collection(value: &Value) -> Result<Collection> {
    let config: Collection = serde_json::from_value(value.clone())?;
    ensure!(
        (1..=MAX_SOURCES).contains(&config.sources.len()),
        "Choose one to {MAX_SOURCES} approved sources"
    );
    let mut labels = std::collections::HashSet::new();
    for source in &config.sources {
        let label = source.label.trim();
        ensure!(
            !label.is_empty() && source.label.len() <= 96 && labels.insert(label),
            "Each source needs a distinct short label"
        );
        ensure!(
            source.read.args.is_object(),
            "Tool arguments must be an object"
        );
        ensure!(
            source.rows.len() <= 256 && (source.rows.is_empty() || source.rows.starts_with('/')),
            "Use a JSON pointer to the records array"
        );
        ensure!(
            source.all.len() <= 8
                && (1..=8).contains(&source.include.len())
                && source.include.iter().all(|field| slug(field)),
            "Choose up to eight conditions and one to eight output fields"
        );
        if let Some(window) = &source.window {
            ensure!(
                slug(&window.field) && window.lookback_seconds > 0,
                "Choose a timestamp field and a positive lookback"
            );
        }
        for filter in &source.all {
            filter.validate()?;
        }
    }
    Ok(config)
}

impl Source {
    fn describe(&self) -> String {
        let rows = if self.rows.is_empty() {
            "root"
        } else {
            &self.rows
        };
        format!(
            "{}: {} {} · rows {rows}",
            self.label, self.read.tool, self.read.args
        )
    }

    pub fn render(&self, result: &Value, at: DateTime<Utc>) -> Result<String> {
        let rows = result
            .pointer(&self.rows)
            .and_then(Value::as_array)
            .context("The selected path does not contain a records array")?;
        ensure!(
            rows.len() <= MAX_ROWS,
            "The source returned more than {MAX_ROWS} records; narrow the read"
        );
        let mut shown = Vec::new();
        let mut matched = 0;
        for row in rows {
            ensure!(row.is_object(), "Expected an object for each record");
            if let Some(window) = &self.window
                && !window.contains(row, at)?
            {
                continue;
            }
            let checks = self
                .all
                .iter()
                .map(|filter| verdict(row, filter))
                .collect::<Result<Vec<_>>>()?;
            if checks.contains(&false) {
                continue;
            }
            let fields = self
                .include
                .iter()
                .map(|field| {
                    let value = row
                        .get(field)
                        .with_context(|| format!("Source did not supply {field}"))?;
                    let rendered = value
                        .as_str()
                        .map_or_else(|| value.to_string(), str::to_owned);
                    Ok(format!("{field}: {}", plain(&rendered, 120)))
                })
                .collect::<Result<Vec<_>>>()?;
            matched += 1;
            if shown.len() < DISPLAY_ROWS {
                shown.push(format!("- {}", fields.join(" · ")));
            }
        }
        let mut section = format!("{}\nSource: {}", plain(&self.label, 96), self.read.tool);
        if matched == 0 {
            section.push_str(if self.empty_is_gap {
                "\n证据缺口 / Evidence gap: no matching record from this source"
            } else {
                "\n无匹配记录 / No matching records"
            });
        } else {
            section.push('\n');
            section.push_str(&shown.join("\n"));
            if matched > DISPLAY_ROWS {
                section.push_str(&format!("\n… (+{})", matched - DISPLAY_ROWS));
            }
        }
        Ok(section)
    }
}

pub fn schema() -> Value {
    json!({"type":"object","required":["sources"],"additionalProperties":false,
    "properties":{"sources":{"type":"array","minItems":1,"maxItems":MAX_SOURCES,"items":{
        "type":"object","required":["label","read","rows","include"],"additionalProperties":false,
        "properties":{
            "window":{"type":"object","required":["field","lookbackSeconds"],"additionalProperties":false,"properties":{
                "field":{"type":"string","description":"RFC 3339 timestamp field"},
                "lookbackSeconds":{"type":"integer","minimum":1,"maximum":u32::MAX}
            }},
            "emptyIsGap":{"type":"boolean","description":"Mark an empty selection as an evidence gap"},
            "label":{"type":"string"},"read":Fetch::schema(),
            "rows":{"type":"string","description":"JSON pointer to the array of records. Use an empty string for a root array."},
            "all":{"type":"array","maxItems":8,"items":Predicate::schema()},
            "include":{"type":"array","minItems":1,"maxItems":8,"items":{"type":"string"}}
        }
    }}}})
}

pub fn describe(value: &Value) -> Result<Vec<String>> {
    let mut details = Vec::new();
    for source in collection(value)?.sources {
        details.push(source.describe());
        if let Some(window) = &source.window {
            details.push(format!(
                "{}: {} in the last {} seconds ending at the occurrence",
                source.label, window.field, window.lookback_seconds
            ));
        }
        if source.empty_is_gap {
            details.push(format!(
                "{}: report an evidence gap if no record matches",
                source.label
            ));
        }
        details.extend(
            source
                .all
                .iter()
                .map(|predicate| format!("{}: {}", source.label, predicate.describe())),
        );
        details.push(format!(
            "{} show: {}",
            source.label,
            source.include.join(", ")
        ));
    }
    Ok(details)
}
