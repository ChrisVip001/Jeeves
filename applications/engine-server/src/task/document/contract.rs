//! A text upload and one checked output file. Admission, model execution and approval belong to the host.
use anyhow::{Context, Result, ensure};
use jeeves_runtime::verification::verify::Acceptance;
use std::path::{Component, Path};

pub struct Contract<'a> {
    pub destination: &'a str,
    checks: &'a [Acceptance],
    json: bool,
}

fn file(check: &Acceptance) -> Option<&str> {
    match check {
        Acceptance::FileExists { path }
        | Acceptance::FileContains { path, .. }
        | Acceptance::JsonEquals { path, .. } => Some(path),
        _ => None,
    }
}

impl<'a> Contract<'a> {
    pub fn select(checks: &'a [Acceptance]) -> Option<Self> {
        let destination = file(checks.first()?)?;
        let path = Path::new(destination);
        if !matches!(path.components().next(), Some(Component::Normal(_)))
            || path.file_name()?.to_str()? != destination
            || destination.starts_with('.')
            || destination.contains(['\\', '\0'])
        {
            return None;
        }
        let json = match path.extension()?.to_str()? {
            "md" => false,
            "json" => true,
            _ => return None,
        };
        checks
            .iter()
            .all(|check| {
                file(check) == Some(destination)
                    && (json || !matches!(check, Acceptance::JsonEquals { .. }))
            })
            .then_some(Self {
                destination,
                checks,
                json,
            })
    }

    pub fn verify(&self, destination: &str, body: &str) -> Result<()> {
        ensure!(
            self.destination == destination,
            "Document destination changed"
        );
        let payload = self
            .json
            .then(|| serde_json::from_str::<serde_json::Value>(body))
            .transpose()
            .context("Document must contain valid JSON")?;
        for check in self.checks {
            let matches = match check {
                Acceptance::FileExists { .. } => true,
                Acceptance::FileContains { pattern, min, .. } => {
                    body.matches(pattern).count() >= *min
                }
                Acceptance::JsonEquals {
                    pointer, expected, ..
                } => payload.as_ref().and_then(|v| v.pointer(pointer)) == Some(expected),
                _ => false,
            };
            ensure!(
                matches,
                "Document proposal does not satisfy the requested file checks"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn structural_values_are_checked_before_approval() {
        let checks = [Acceptance::JsonEquals {
            path: "inventory.json".into(),
            pointer: "/stock".into(),
            expected: 37.into(),
        }];
        let contract = Contract::select(&checks).unwrap();
        assert!(contract.verify("inventory.json", r#"{"stock":37}"#).is_ok());
        for wrong in [
            r#"{"stock":"37"}"#,
            r#"{"text":"stock 37"}"#,
            "invalid",
            "null",
        ] {
            assert!(contract.verify("inventory.json", wrong).is_err());
        }
        assert!(contract.verify("other.json", r#"{"stock":37}"#).is_err());
    }

    #[test]
    fn only_the_supported_single_file_contract_is_selected() {
        let exists = |path: &str| Acceptance::FileExists { path: path.into() };
        for path in [
            "../report.md",
            ".settings.json",
            "sub/report.md",
            "sub\\report.json",
            "report.exe",
        ] {
            assert!(Contract::select(&[exists(path)]).is_none());
        }
        assert!(Contract::select(&[exists("a.md"), exists("b.md")]).is_none());
        assert!(
            Contract::select(&[exists("notes.md")])
                .unwrap()
                .verify("notes.md", "text")
                .is_ok()
        );
        assert!(
            Contract::select(&[exists("notes.json")])
                .unwrap()
                .verify("notes.json", "text")
                .is_err()
        );
    }
}
