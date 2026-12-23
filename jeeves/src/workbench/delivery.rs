//! Delivery facts are independent of the CLI, shell transcript and snapshot backend.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandOutcome {
    Exit(i64),
    TimedOut(u64),
    Blocked,
    NoExitCode,
    Unconfirmed,
    Background,
}

impl CommandOutcome {
    pub fn succeeded(self) -> bool {
        matches!(self, Self::Exit(0) | Self::Background)
    }
}

impl std::fmt::Display for CommandOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exit(code) => write!(f, "exit {code}"),
            Self::TimedOut(seconds) => write!(f, "timed out after {seconds}s"),
            Self::Blocked => f.write_str("blocked by hook"),
            Self::NoExitCode => f.write_str("no exit code"),
            Self::Unconfirmed => f.write_str("unconfirmed"),
            Self::Background => f.write_str("background job started"),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Verification {
    #[default]
    NotRun,
    Passed,
    Failed,
    Stale,
    Unknown,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ExecutionEvidence {
    pub response: String,
    pub commands: usize,
    pub failed: usize,
    pub unconfirmed: usize,
    pub files_changed: Option<usize>,
    pub verification: Verification,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
}

impl ExecutionEvidence {
    pub fn for_turn(
        outcomes: &[CommandOutcome],
        response: &str,
        files_changed: Option<usize>,
    ) -> Self {
        let mut evidence = Self {
            response: response.into(),
            commands: outcomes.len(),
            files_changed,
            ..Self::default()
        };
        for result in outcomes {
            match result {
                CommandOutcome::Unconfirmed => evidence.unconfirmed += 1,
                success if success.succeeded() => {}
                _ => evidence.failed += 1,
            }
        }
        if evidence.unconfirmed > 0 || response == "interrupted" {
            evidence.verification = Verification::Unknown;
        }
        evidence
    }

    pub fn record_check(&mut self, command: &str, matches: Option<bool>, code: Option<i64>) {
        self.check = Some(command.to_owned());
        self.verification = match (matches, code) {
            (Some(false), _) => Verification::Stale,
            (None, _) | (_, None) => Verification::Unknown,
            (Some(true), Some(0)) => Verification::Passed,
            (Some(true), Some(_)) => Verification::Failed,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepting_an_answer_does_not_verify_commands_or_a_changed_revision() {
        use CommandOutcome::*;
        let mut facts = ExecutionEvidence::for_turn(
            &[Exit(0), Exit(7), TimedOut(1), Blocked, NoExitCode],
            "completed",
            Some(1),
        );
        assert_eq!((facts.commands, facts.failed, facts.unconfirmed), (5, 4, 0));
        assert_eq!(facts.verification, Verification::NotRun);
        for (same, exit, expected) in [
            (Some(true), Some(0), Verification::Passed),
            (Some(true), Some(8), Verification::Failed),
            (Some(false), Some(0), Verification::Stale),
            (None, Some(0), Verification::Unknown),
            (Some(true), None, Verification::Unknown),
        ] {
            facts.record_check("check", same, exit);
            assert_eq!(facts.verification, expected);
        }
        let pending = ExecutionEvidence::for_turn(&[Unconfirmed], "error", None);
        assert_eq!(pending.unconfirmed, 1);
        assert_eq!(pending.verification, Verification::Unknown);
    }
}
