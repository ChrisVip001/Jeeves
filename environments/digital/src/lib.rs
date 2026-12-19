//! Process and output primitives shared by the host shell and its hooks.
mod shell;
pub use shell::run_piped;

/// Bounded preview used by the General host for model observations while the full
/// command log stays at `log_path`. Keeps the head and tail of long output.
pub fn preview_output(output: &str, log_path: &std::path::Path) -> String {
    const LIMIT: usize = 24_000;
    if output.len() <= LIMIT {
        return output.to_owned();
    }
    let left = output.floor_char_boundary(LIMIT / 2);
    let right = output.ceil_char_boundary(output.len() - LIMIT / 2);
    format!(
        "full log: {}\n{}\n... output truncated ...\n{}",
        log_path.display(),
        &output[..left],
        &output[right..]
    )
}

#[cfg(test)]
mod preview_tests {
    #[test]
    fn unicode_preview_does_not_duplicate_overlapping_edges() {
        let raw = "中🙂".repeat(3600);
        let result = super::preview_output(&raw, std::path::Path::new("a.log"));
        assert!(result.len() < raw.len());
        assert!(result.starts_with("full log: a.log\n"));
        assert!(!result.contains('\u{fffd}'));
        assert!(result.matches('中').count() <= 3600);
    }
}
