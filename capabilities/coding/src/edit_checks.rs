//! Bounded post-edit diagnostics for the owner-approved command runner.
use jeeves_verify::verify::{CommandOutcome, CommandRunner};
use std::{path::PathBuf, time::Duration};

const OUTPUT_LIMIT: usize = 4096;
const EDIT_CHECK_TIMEOUT: Duration = Duration::from_mins(1);

/// At most `OUTPUT_LIMIT` bytes, cut on a character boundary, with an honest marker.
fn clip(text: &str) -> String {
    let text = text.trim();
    if text.len() <= OUTPUT_LIMIT {
        return text.to_string();
    }
    let end = text.floor_char_boundary(OUTPUT_LIMIT.min(text.len()));
    format!("{}\n… (output cut at {OUTPUT_LIMIT} bytes)", &text[..end])
}

pub fn render(name: &str, outcome: Option<CommandOutcome>) -> String {
    match outcome {
        None => format!(
            "[check {name}] not finished within {}s",
            EDIT_CHECK_TIMEOUT.as_secs()
        ),
        Some(CommandOutcome::Skipped(why)) => format!("[check {name}] not run: {why}"),
        Some(CommandOutcome::Ran { code: 0, .. }) => format!("[check {name}] passed"),
        Some(CommandOutcome::Ran { code, output }) => {
            format!("[check {name}] exit {code}\n{}", clip(&output))
        }
    }
}

pub async fn run(
    runner: &dyn CommandRunner,
    check: &jeeves_protocol::CodeCheckSpec,
    cwd: PathBuf,
) -> String {
    let outcome = tokio::time::timeout(EDIT_CHECK_TIMEOUT, runner.run(check.argv.clone(), cwd))
        .await
        .ok();
    render(&check.name, outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn outcomes_render_as_diagnostics_the_model_can_act_on() {
        assert_eq!(
            render(
                "t",
                Some(CommandOutcome::Ran {
                    code: 0,
                    output: String::new()
                })
            ),
            "[check t] passed"
        );
        let failed = render(
            "t",
            Some(CommandOutcome::Ran {
                code: 1,
                output: "error[E0308]".into(),
            }),
        );
        assert!(failed.starts_with("[check t] exit 1\n") && failed.contains("E0308"));
        assert_eq!(
            render("t", Some(CommandOutcome::Skipped("exec off".into()))),
            "[check t] not run: exec off"
        );
        assert!(render("t", None).contains("not finished within"));
        let long = render(
            "t",
            Some(CommandOutcome::Ran {
                code: 2,
                output: "é".repeat(5000),
            }),
        );
        assert!(long.len() < OUTPUT_LIMIT + 100 && long.contains("output cut"));
    }
}
