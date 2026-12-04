//! Context usage breakdown assembled by the turn engine and read by the memory center.
use jeeves_protocol::{ContextPart, ContextUsage};

pub fn usage_of(parts: Vec<(&str, usize)>, budget_tokens: usize, warn_at: i32) -> ContextUsage {
    let parts: Vec<ContextPart> = parts
        .into_iter()
        .map(|(name, tokens)| ContextPart {
            name: name.to_string(),
            tokens: i32::try_from(tokens).unwrap_or(i32::MAX),
        })
        .collect();
    let used: usize = parts.iter().map(|p| p.tokens.max(0) as usize).sum();
    let ratio = if budget_tokens == 0 {
        0.0
    } else {
        used as f64 / budget_tokens as f64
    };
    let notice = (ratio * 100.0 >= warn_at as f64).then(|| {
        format!(
            "Context is {:.0}% used ({} / {} tokens): it should be compacted soon.",
            ratio * 100.0,
            used,
            budget_tokens
        )
    });
    ContextUsage {
        used_tokens: i32::try_from(used).unwrap_or(i32::MAX),
        budget_tokens: i32::try_from(budget_tokens).unwrap_or(i32::MAX),
        ratio,
        parts,
        notice,
    }
}
