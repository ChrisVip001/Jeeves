//! Token estimation: a number for "how far from the context cap".
//!
//! One use — deciding when to compact working memory (`runtime.compact_threshold`).
//! **Accurate usage always comes from the provider-reported `usage`** (the number for
//! pricing and traces); this only needs the magnitude right: its sole effect is compaction timing.
//!
//! The encoder is cl100k (a common cross-vendor approximation): Claude, Gemini, and
//! DeepSeek tokenizers all differ, and a vocabulary per vendor is not worth it. Chinese is
//! **overestimated** here (about 1–2 tokens/char; native tokenizers are leaner), so
//! compaction comes a bit earlier — acceptable; the reverse (overflow, wasted requests) is not.
//!
//! The vocabulary is compiled into the binary (`cl100k_base_singleton`); no network, no files.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::{ContentBlock, Message, ToolSchema};

/// Fixed overhead per message (role, separators, etc.). A rough guess, not exact.
const PER_MESSAGE_OVERHEAD: usize = 4;

/// Envelope overhead per request (system section header, tools section header, etc.).
const PER_REQUEST_OVERHEAD: usize = 8;

/// Prepare the shared vocabulary while the host opens its remaining services.
pub fn warm_tokenizer() {
    cl100k_base_singleton();
}

/// Token count of a text (approximate).
pub fn estimate_text(text: &str) -> usize {
    let text = text.trim();
    if text.is_empty() {
        return 0;
    }
    cl100k_base_singleton().encode_ordinary(text).len()
}

/// Token count of a set of messages (including per-message overhead).
pub fn estimate_messages(messages: &[Message]) -> usize {
    messages.iter().map(estimate_message).sum()
}

/// Token count of tool declarations (name + description + schema text).
///
/// This chunk is not small once tools pile up (a dozen MCP tools is thousands of tokens),
/// and it **is** part of what eats the context — leave it out and compaction comes too late.
pub fn estimate_tools(tools: &[ToolSchema]) -> usize {
    if tools.is_empty() {
        return 0;
    }
    PER_REQUEST_OVERHEAD
        + tools
            .iter()
            .map(|tool| {
                estimate_text(&tool.name)
                    + estimate_text(&tool.description)
                    + estimate_text(&tool.input_schema.to_string())
            })
            .sum::<usize>()
}

fn estimate_message(message: &Message) -> usize {
    PER_MESSAGE_OVERHEAD
        + message
            .content
            .iter()
            .map(|block| match block {
                ContentBlock::ContinuationRoute { .. } => 0,
                ContentBlock::Text { text } | ContentBlock::OpenAiReasoning { text } => {
                    estimate_text(text)
                }
                ContentBlock::Thinking { thinking, .. } => estimate_text(thinking),
                ContentBlock::RedactedThinking { data } => data.len() / 4,
                ContentBlock::ResponseItem { item } => estimate_text(&item.to_string()),
                ContentBlock::ToolUse { name, input, .. } => {
                    estimate_text(name) + estimate_text(&input.to_string())
                }
                ContentBlock::ToolResult { content, .. } => estimate_text(content),
                ContentBlock::Image { data, .. } => (data.len() * 3 / 4 / 256).clamp(200, 8_000),
            })
            .sum::<usize>()
}

/// Per-turn memo of message and tool estimates, keyed by content.
///
/// A loop iteration re-estimates the whole history while only its tail is new; encoding
/// dominates that cost, and hashing a message is far cheaper than encoding it. Keys are
/// content fingerprints, so trimmed, compacted or edited messages miss and are re-encoded.
#[derive(Default)]
pub struct TokenCache {
    messages: HashMap<u64, usize>,
    tools: Option<(u64, usize)>,
    encoded: usize,
}

impl TokenCache {
    /// Same value as [`estimate_messages`].
    pub fn messages(&mut self, messages: &[Message]) -> usize {
        messages
            .iter()
            .map(|message| {
                let key = fingerprint(message);
                *self.messages.entry(key).or_insert_with(|| {
                    self.encoded += 1;
                    estimate_message(message)
                })
            })
            .sum()
    }

    /// Same value as [`estimate_tools`].
    pub fn tools(&mut self, tools: &[ToolSchema]) -> usize {
        let mut hasher = DefaultHasher::new();
        for tool in tools {
            tool.name.hash(&mut hasher);
            tool.description.hash(&mut hasher);
            tool.input_schema.to_string().hash(&mut hasher);
        }
        let key = hasher.finish();
        match self.tools {
            Some((cached, size)) if cached == key => size,
            _ => {
                let size = estimate_tools(tools);
                self.tools = Some((key, size));
                size
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn encoded(&self) -> usize {
        self.encoded
    }
}

fn fingerprint(message: &Message) -> u64 {
    let mut hasher = DefaultHasher::new();
    (message.role as u8).hash(&mut hasher);
    for block in &message.content {
        match block {
            ContentBlock::ContinuationRoute { route } => (0u8, route).hash(&mut hasher),
            ContentBlock::OpenAiReasoning { text } => (1u8, text).hash(&mut hasher),
            ContentBlock::ResponseItem { item } => (2u8, item.to_string()).hash(&mut hasher),
            ContentBlock::Thinking { thinking, .. } => (3u8, thinking).hash(&mut hasher),
            ContentBlock::RedactedThinking { data } => (4u8, data.len()).hash(&mut hasher),
            ContentBlock::Text { text } => (5u8, text).hash(&mut hasher),
            ContentBlock::ToolUse { name, input, .. } => {
                (6u8, name, input.to_string()).hash(&mut hasher)
            }
            ContentBlock::ToolResult { content, .. } => (7u8, content).hash(&mut hasher),
            ContentBlock::Image { data, .. } => (8u8, data.len()).hash(&mut hasher),
        }
    }
    hasher.finish()
}

use tiktoken_rs::cl100k_base_singleton;
