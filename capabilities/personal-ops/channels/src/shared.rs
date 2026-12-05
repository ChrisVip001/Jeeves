//! Shared channel primitives: allowlist, deduplication, identity, approval prompts and splitting.
use rand::RngExt;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

/// Who may talk to the bot. Empty = answer everyone; `claim` = answer nobody and report first sender.
#[derive(Clone, Debug)]
pub struct Allowlist {
    ids: HashSet<String>,
    pub claiming: bool,
}

impl Allowlist {
    pub fn new(ids: &[String], claim: bool) -> Self {
        let cleaned: HashSet<String> = ids
            .iter()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
            .collect();
        let claiming = claim && cleaned.is_empty();
        Self {
            ids: cleaned,
            claiming,
        }
    }

    pub fn restricted(&self) -> bool {
        !self.ids.is_empty()
    }

    pub fn is_sole_member(&self, id: &str) -> bool {
        self.ids.len() == 1 && self.ids.contains(id)
    }

    pub fn allows(&self, id: &str) -> bool {
        self.ids.is_empty() || self.ids.contains(id)
    }
}

/// Bounded TTL deduplication table keyed by `<channel>:<messageId>`.
pub struct Dedupe {
    seen: HashMap<String, Instant>,
    order: VecDeque<String>,
    ttl: Duration,
    max: usize,
}

impl Dedupe {
    pub fn new(ttl: Duration, max: usize) -> Self {
        Self {
            seen: HashMap::new(),
            order: VecDeque::new(),
            ttl,
            max,
        }
    }

    pub fn claim(&mut self, key: &str, now: Instant) -> bool {
        if let Some(&at) = self.seen.get(key)
            && now.saturating_duration_since(at) < self.ttl
        {
            return false;
        }
        self.seen.remove(key);
        self.seen.insert(key.to_string(), now);
        self.order.push_back(key.to_string());
        while self.seen.len() > self.max {
            if let Some(oldest) = self.order.pop_front() {
                if self.seen.len() >= self.max {
                    self.seen.remove(&oldest);
                }
            } else {
                break;
            }
        }
        true
    }

    pub fn sweep(&mut self, now: Instant) {
        self.seen
            .retain(|_, &mut at| now.saturating_duration_since(at) < self.ttl);
        let seen = &self.seen;
        self.order.retain(|k| seen.contains_key(k));
    }
}

impl Default for Dedupe {
    fn default() -> Self {
        Self::new(Duration::from_secs(30 * 60), 1000)
    }
}

pub fn source_key(channel: &str, message_id: &str) -> String {
    format!("{channel}:{message_id}")
}

pub fn conversation_of(channel: &str, user_id: &str) -> String {
    format!("{channel}:{user_id}")
}

const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub fn pairing_code(length: usize) -> String {
    let mut rng = rand::rng();
    (0..length)
        .map(|_| ALPHABET[rng.random_range(0..ALPHABET.len())] as char)
        .collect()
}

#[derive(Clone, Debug)]
pub struct ApprovalPromptInput {
    pub turn_id: String,
    pub request_id: String,
    pub version: i32,
    pub tool: String,
    pub args_preview: String,
    pub reason: String,
    pub expires_in_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalPromptKind {
    Buttons,
    Reply,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalPrompt {
    pub kind: ApprovalPromptKind,
    pub text: String,
}

pub fn approval_prompt(request: &ApprovalPromptInput, buttons: bool) -> ApprovalPrompt {
    let minutes = ((request.expires_in_ms as f64) / 60_000.0).round().max(1.0) as i64;
    let mut lines = vec![
        format!("Wants to run: {}", request.tool),
        request.args_preview.clone(),
        format!("Why it asks: {}", request.reason),
        format!(
            "No answer within {minutes} min counts as a no. Only listed dispatchers can answer, once."
        ),
    ];
    if buttons {
        return ApprovalPrompt {
            kind: ApprovalPromptKind::Buttons,
            text: lines.join("\n"),
        };
    }
    let id = format!("{} v{}", request.request_id, request.version);
    lines.push(format!(
        "Reply \"1 {id}\" to approve once, or \"2 {id}\" to deny."
    ));
    ApprovalPrompt {
        kind: ApprovalPromptKind::Reply,
        text: lines.join("\n"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalReply {
    pub request_id: String,
    pub version: i32,
    pub approved: bool,
}

pub fn parse_approval_reply(text: &str) -> Option<ApprovalReply> {
    let mut parts = text.split_whitespace();
    let choice = parts.next()?;
    let approved = match choice {
        "1" => true,
        "2" => false,
        _ => return None,
    };
    let request_id = parts.next()?.to_string();
    let ver_str = parts.next()?.strip_prefix('v')?;
    if parts.next().is_some() {
        return None;
    }
    let version = ver_str.parse::<i32>().ok()?;
    Some(ApprovalReply {
        request_id,
        version,
        approved,
    })
}

/// Split a long reply into pieces within `limit` characters, preferring newline boundaries past halfway.
pub fn split_message(text: &str, limit: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= limit {
        return vec![text.to_string()];
    }
    let mut chunks = Vec::new();
    let mut start = 0;
    while chars.len() - start > limit {
        let end = start + limit;
        let newline = chars[start..end].iter().rposition(|&c| c == '\n');
        let cut = match newline {
            Some(pos) if pos > limit / 2 => start + pos,
            _ => end,
        };
        chunks.push(chars[start..cut].iter().collect());
        start = cut;
        if chars.get(start) == Some(&'\n') {
            start += 1;
        }
    }
    if start < chars.len() {
        chunks.push(chars[start..].iter().collect());
    }
    chunks
}
