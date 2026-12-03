//! `hooks.json`: its shape, its validation and the matcher rule.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

pub const FILE: &str = "hooks.json";
/// Context a hook adds is capped like Claude Code's (characters, not bytes).
pub const CONTEXT_CAP: usize = 10_000;
const DEFAULT_TIMEOUT_SECS: u64 = 60;
const MAX_TIMEOUT_SECS: u64 = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Event {
    PreToolUse,
    PostToolUse,
    PostToolUseFailure,
    UserPromptSubmit,
    Stop,
    SubagentStart,
    SubagentStop,
}

impl Event {
    pub const ALL: [Event; 7] = [
        Event::PreToolUse,
        Event::PostToolUse,
        Event::PostToolUseFailure,
        Event::UserPromptSubmit,
        Event::Stop,
        Event::SubagentStart,
        Event::SubagentStop,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Event::PreToolUse => "PreToolUse",
            Event::PostToolUse => "PostToolUse",
            Event::PostToolUseFailure => "PostToolUseFailure",
            Event::UserPromptSubmit => "UserPromptSubmit",
            Event::Stop => "Stop",
            Event::SubagentStart => "SubagentStart",
            Event::SubagentStop => "SubagentStop",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|event| event.name() == name)
    }

    /// Tool events match on the tool name; the others take no matcher.
    pub(crate) fn has_matcher(self) -> bool {
        matches!(
            self,
            Event::PreToolUse | Event::PostToolUse | Event::PostToolUseFailure
        )
    }

    /// Gate events stop an action before it happens, so `onFailure: "block"` means something.
    pub(crate) fn is_gate(self) -> bool {
        matches!(self, Event::PreToolUse | Event::UserPromptSubmit)
    }

    pub(crate) fn can_block(self) -> bool {
        self != Event::SubagentStart
    }

    pub(crate) fn plain_text_is_context(self) -> bool {
        matches!(self, Event::UserPromptSubmit | Event::SubagentStart)
    }
}

#[derive(Debug)]
pub(crate) enum Matcher {
    All,
    Exact(Vec<String>),
    Pattern(regex::Regex),
}

impl Matcher {
    /// Claude Code's matcher rule: empty or `*` matches all; only letters, digits, `_`, `-`,
    /// spaces, `,` and `|` is an exact list; anything else is an unanchored regex.
    pub(crate) fn parse(text: Option<&str>) -> Result<Self, String> {
        let text = text.map(str::trim).unwrap_or("");
        if text.is_empty() || text == "*" {
            return Ok(Self::All);
        }
        if text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '|' | ',' | ' '))
        {
            return Ok(Self::Exact(
                text.split(['|', ','])
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .collect(),
            ));
        }
        regex::Regex::new(text)
            .map(Self::Pattern)
            .map_err(|error| format!("matcher {text:?} is not a valid regex: {error}"))
    }

    pub(crate) fn matches(&self, subject: &str) -> bool {
        match self {
            Self::All => true,
            Self::Exact(names) => names.iter().any(|name| name == subject),
            Self::Pattern(pattern) => pattern.is_match(subject),
        }
    }
}

#[derive(Debug)]
pub(crate) enum Transport {
    Command {
        program: String,
        args: Vec<String>,
    },
    Http {
        url: String,
        headers: Vec<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    },
}

#[derive(Debug)]
pub(crate) struct Handler {
    pub(crate) transport: Transport,
    pub(crate) timeout: Duration,
    pub(crate) block_on_failure: bool,
}

impl Handler {
    pub(crate) fn label(&self) -> &str {
        match &self.transport {
            Transport::Command { program, .. } => program,
            Transport::Http { url, .. } => url,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Group {
    pub(crate) matcher: Matcher,
    pub(crate) handlers: Vec<Handler>,
}

/// One parsed `hooks.json`.
#[derive(Debug, Default)]
pub struct Config {
    pub(crate) disabled: bool,
    pub(crate) groups: BTreeMap<Event, Vec<Group>>,
}

impl Config {
    fn handler_count(&self) -> usize {
        self.groups
            .values()
            .flatten()
            .map(|group| group.handlers.len())
            .sum()
    }

    /// One line for the startup log.
    pub fn summary(&self) -> String {
        if self.disabled {
            return "disableAllHooks is true; no hook runs".into();
        }
        let per_event: Vec<String> = self
            .groups
            .iter()
            .map(|(event, groups)| {
                let count: usize = groups.iter().map(|group| group.handlers.len()).sum();
                format!("{}×{count}", event.name())
            })
            .collect();
        format!(
            "{} handler(s): {}",
            self.handler_count(),
            per_event.join(", ")
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawFile {
    #[serde(default)]
    disable_all_hooks: bool,
    #[serde(default)]
    hooks: BTreeMap<String, Vec<RawGroup>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGroup {
    #[serde(default)]
    matcher: Option<String>,
    hooks: Vec<RawHandler>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawHandler {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    timeout: Option<u64>,
    #[serde(default)]
    on_failure: Option<String>,
}

/// Parse and validate `hooks.json`. Any problem rejects the whole file.
pub fn parse(text: &str) -> Result<Config, String> {
    let value: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    if !value.is_object() {
        return Err("the file must be a JSON object with a \"hooks\" key".into());
    }
    let raw: RawFile = serde_json::from_value(value).map_err(|error| error.to_string())?;
    let mut groups: BTreeMap<Event, Vec<Group>> = BTreeMap::new();
    for (name, list) in raw.hooks {
        let event = Event::parse(&name).ok_or_else(|| {
            let known: Vec<&str> = Event::ALL.iter().map(|event| event.name()).collect();
            format!("unknown event {name:?} (known: {})", known.join(", "))
        })?;
        for raw_group in list {
            let matcher = Matcher::parse(raw_group.matcher.as_deref())?;
            if !event.has_matcher() && !matches!(matcher, Matcher::All) {
                return Err(format!("{name} takes no matcher"));
            }
            let handlers = raw_group
                .hooks
                .into_iter()
                .map(|handler| handler_of(event, handler))
                .collect::<Result<Vec<_>, _>>()?;
            groups
                .entry(event)
                .or_default()
                .push(Group { matcher, handlers });
        }
    }
    Ok(Config {
        disabled: raw.disable_all_hooks,
        groups,
    })
}

fn handler_of(event: Event, raw: RawHandler) -> Result<Handler, String> {
    let name = event.name();
    let transport = match raw.kind.as_str() {
        "command" => {
            let program = raw
                .command
                .filter(|command| !command.trim().is_empty())
                .ok_or_else(|| format!("a {name} command handler needs \"command\""))?;
            if raw.url.is_some() || !raw.headers.is_empty() {
                return Err(format!(
                    "a {name} command handler cannot have \"url\" or \"headers\""
                ));
            }
            Transport::Command {
                program,
                args: raw.args,
            }
        }
        "http" => {
            let url = raw
                .url
                .filter(|url| url.starts_with("http://") || url.starts_with("https://"))
                .ok_or_else(|| format!("a {name} http handler needs an http(s) \"url\""))?;
            if raw.command.is_some() || !raw.args.is_empty() {
                return Err(format!(
                    "a {name} http handler cannot have \"command\" or \"args\""
                ));
            }
            let headers = raw
                .headers
                .into_iter()
                .map(|(key, value)| {
                    let header = reqwest::header::HeaderName::from_bytes(key.as_bytes())
                        .map_err(|_| format!("{key:?} is not a valid header name"))?;
                    let value = reqwest::header::HeaderValue::from_str(&value)
                        .map_err(|_| format!("the value of header {key:?} is not valid"))?;
                    Ok((header, value))
                })
                .collect::<Result<Vec<_>, String>>()?;
            Transport::Http { url, headers }
        }
        other => {
            return Err(format!(
                "handler type {other:?} is not supported (use \"command\" or \"http\")"
            ));
        }
    };
    let timeout = match raw.timeout {
        None => DEFAULT_TIMEOUT_SECS,
        Some(secs @ 1..=MAX_TIMEOUT_SECS) => secs,
        Some(secs) => {
            return Err(format!(
                "timeout {secs} is outside 1–{MAX_TIMEOUT_SECS} seconds"
            ));
        }
    };
    let block_on_failure = match raw.on_failure.as_deref() {
        None | Some("continue") => false,
        Some("block") if event.is_gate() => true,
        Some("block") => {
            return Err(format!(
                "onFailure \"block\" applies only to PreToolUse and UserPromptSubmit, not {name}"
            ));
        }
        Some(other) => {
            return Err(format!(
                "onFailure must be \"continue\" or \"block\", not {other:?}"
            ));
        }
    };
    Ok(Handler {
        transport,
        timeout: Duration::from_secs(timeout),
        block_on_failure,
    })
}
