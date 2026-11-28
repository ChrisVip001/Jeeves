//! Evaluate a human-owned goal against the recorded conversation without tools.
use jeeves_provider::{ContentBlock, CreateRequest, Message, Resolved};
use serde_json::Value;

/// How many characters of transcript the judge may read at most (a cheap model, but not free).
const JUDGE_TRANSCRIPT_CHARS: usize = 8_000;
/// The judge's output cap: it should only return one JSON.
const JUDGE_MAX_TOKENS: i32 = 512;

/// The judge's one-sentence conclusion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judgement {
    pub ok: bool,
    pub impossible: bool,
    pub reason: String,
}

/// Ask the judge to look once. Failure is an `Err` (the caller stops continuing and **keeps the goal**).
pub async fn judge(
    resolved: &Resolved,
    condition: &str,
    transcript: &str,
) -> Result<Judgement, String> {
    let system = "You are deciding whether a long-running goal has been met. Judge only from the conversation record you were given — you cannot call tools, and you should not do the work yourself.\nReply with one JSON object and nothing else:\n{\"ok\": bool, \"impossible\": bool, \"reason\": \"one sentence\"}\nok means the goal has been met; impossible means it cannot be done under the current conditions. They cannot both be true. reason states the evidence in one sentence, in English.";
    let looked: String = transcript.chars().take(JUDGE_TRANSCRIPT_CHARS).collect();
    let user = format!("Goal: {condition}\n\nConversation record:\n{looked}");

    let response = resolved
        .client
        .create(CreateRequest {
            cache_prefix: None,
            model: resolved.small_model.clone(),
            system: Some(system.to_string()),
            messages: vec![Message::user_text(user)],
            tools: Vec::new(),
            max_tokens: JUDGE_MAX_TOKENS,
        })
        .await
        .map_err(|e| format!("the judge call failed: {e}"))?;

    let text = response
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    let json = jeeves_provider::extract_json(&text).ok_or_else(|| {
        format!(
            "the judge returned no JSON: {}",
            text.chars().take(200).collect::<String>()
        )
    })?;
    let value: Value = serde_json::from_str(&json)
        .map_err(|e| format!("the judge's JSON could not be read: {e} ({json})"))?;

    let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let impossible = value
        .get("impossible")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let reason = value
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("(the judge gave no reason)")
        .to_string();

    if ok && impossible {
        return Ok(Judgement {
            ok: false,
            impossible: false,
            reason: format!(
                "the judge contradicted itself (ok and impossible both true); counting it as not met: {reason}"
            ),
        });
    }
    Ok(Judgement {
        ok,
        impossible,
        reason,
    })
}

/// Give the tool-free judge the recent conversation and the current reply.
pub(crate) async fn judge_transcript(
    pool: &sqlx::SqlitePool,
    session_id: &str,
    reply: &str,
) -> String {
    let history = jeeves_state::Chat::new(pool.clone())
        .session_history(session_id)
        .await
        .unwrap_or_default();
    if history.is_empty() {
        return format!("assistant: {reply}");
    }
    let mut out = String::new();
    let recent = history.len().saturating_sub(8);
    for (role, content) in &history[recent..] {
        out.push_str(&format!("{role}: {content}\n"));
    }
    out.push_str(&format!("assistant: {reply}"));
    out
}
