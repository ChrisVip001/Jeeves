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

#[cfg(test)]
mod tests {
    use super::usage_of;

    #[test]
    fn the_meter_warns_at_the_threshold_it_was_given() {
        let full = usage_of(
            vec![("soul", 100), ("memory", 50), ("history", 850)],
            1000,
            85,
        );
        assert_eq!(full.used_tokens, 1_000);
        assert!(
            (full.ratio - 1.0).abs() < 1e-9,
            "the ratio is computed against the budget: {}",
            full.ratio
        );
        assert!(full.notice.is_some(), "100% has to warn");

        let calm = usage_of(vec![("soul", 100), ("history", 400)], 1000, 85);
        assert_eq!(calm.used_tokens, 500);
        assert!(calm.notice.is_none(), "50% must not warn");
    }

    #[test]
    fn a_missing_budget_reads_as_zero_rather_than_infinity() {
        let usage = usage_of(vec![("soul", 120)], 0, 85);
        assert_eq!(usage.ratio, 0.0);
        assert!(usage.notice.is_none());
    }
}
