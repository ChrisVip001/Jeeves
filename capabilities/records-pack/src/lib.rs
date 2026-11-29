//! Reviewed read descriptors, conditions and ordered projections for structured sources.
mod collection;
use anyhow::{Context, Result, ensure};
pub use collection::{Collection, Source, collection, describe, schema};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Fetch {
    pub tool: String,
    pub args: Value,
}

impl Fetch {
    pub fn schema() -> Value {
        json!({"type":"object","required":["tool","args"],"additionalProperties":false,"properties":{
            "tool":{"type":"string"},"args":{"type":"object"}
        }})
    }
}

#[derive(Deserialize, serde::Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Field {
    String,
    Integer,
    Boolean,
    StringArray,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Predicate {
    pub field: String,
    op: Operator,
    value: Value,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Operator {
    Eq,
    In,
    Contains,
    Lt,
    Gt,
}

impl Predicate {
    pub fn validate_type(&self, field: &Field) -> Result<()> {
        let scalar = |value: &Value| match field {
            Field::String | Field::StringArray => value.is_string(),
            Field::Integer => value.as_i64().is_some(),
            Field::Boolean => value.is_boolean(),
        };
        let valid = match self.op {
            Operator::Contains => *field == Field::StringArray && scalar(&self.value),
            Operator::Lt | Operator::Gt => *field == Field::Integer,
            Operator::Eq => *field != Field::StringArray && scalar(&self.value),
            Operator::In => {
                *field != Field::StringArray
                    && self
                        .value
                        .as_array()
                        .is_some_and(|items| items.iter().all(scalar))
            }
        };
        ensure!(
            valid,
            "Comparison does not match the type of {}",
            self.field
        );
        Ok(())
    }

    pub fn schema() -> Value {
        json!({"type":"object","required":["field","op","value"],"additionalProperties":false,
            "properties":{"field":{"type":"string"},"op":{"enum":["eq","in","contains","lt","gt"]},"value":{"description":"Literal comparison value in the source field format. Arrays for in; a scalar for contains."}}})
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            slug(&self.field),
            "Conditions must reference declared field names"
        );
        let simple = |v: &Value| v.is_string() || v.is_boolean() || v.as_i64().is_some();
        let valid = match self.op {
            Operator::Eq | Operator::Contains => simple(&self.value),
            Operator::In => self
                .value
                .as_array()
                .is_some_and(|items| (1..=32).contains(&items.len()) && items.iter().all(simple)),
            Operator::Lt | Operator::Gt => self.value.as_i64().is_some(),
        };
        ensure!(valid, "Invalid comparison value for {}", self.field);
        Ok(())
    }

    pub fn describe(&self) -> String {
        let operation = match self.op {
            Operator::Eq => "equals",
            Operator::In => "is one of",
            Operator::Contains => "contains",
            Operator::Lt => "less than",
            Operator::Gt => "greater than",
        };
        format!("{} {operation} {}", self.field, self.value)
    }
}

fn less_than(value: &Value, limit: &Value) -> bool {
    value
        .as_i64()
        .zip(limit.as_i64())
        .is_some_and(|(value, limit)| value < limit)
}

pub fn verdict(record: &Value, filter: &Predicate) -> Result<bool> {
    let value = record
        .get(&filter.field)
        .with_context(|| format!("Source did not supply {}", filter.field))?;
    let matches = match filter.op {
        Operator::Eq => value == &filter.value,
        Operator::In => filter
            .value
            .as_array()
            .is_some_and(|choices| choices.contains(value)),
        Operator::Contains => value
            .as_array()
            .is_some_and(|items| items.contains(&filter.value)),
        Operator::Lt => less_than(value, &filter.value),
        Operator::Gt => less_than(&filter.value, value),
    };
    Ok(matches)
}

pub fn slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 96
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
}

pub fn plain(text: &str, max: usize) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = words
        .chars()
        .take(max)
        .map(|c| match c {
            '<' => '‹',
            '>' => '›',
            '[' => '［',
            ']' => '］',
            '\u{60}' => '＇',
            '*' => '＊',
            '_' => '＿',
            '&' => '＆',
            '@' => '＠',
            other if other.is_control() => ' ',
            other => other,
        })
        .collect();
    if words.chars().nth(max).is_some() {
        out.push('…');
    }
    out
}
