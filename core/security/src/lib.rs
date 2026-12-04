//! Authorization shared by interactive tools and durable workflow operations.
use anyhow::Result;
use jeeves_protocol::PermissionMode;
use jeeves_state::session_permissions;
use sqlx::SqlitePool;

pub struct Subject<'a> {
    pub id: &'a str,
    pub run: Option<&'a str>,
    pub mode: Option<PermissionMode>,
}

pub enum Action<'a> {
    Read,
    Delegate,
    Write,
    Reviewed,
    ApprovalRequired,
    Unavailable(&'a str),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny(String),
    RequiresApproval,
}

pub struct Resource<'a> {
    pub tool: &'a str,
    pub digest: &'a str,
}

pub struct Security<'a>(pub &'a SqlitePool);

impl Security<'_> {
    pub async fn authorize(
        &self,
        subject: Subject<'_>,
        action: Action<'_>,
        resource: Resource<'_>,
    ) -> Result<Decision> {
        use PermissionMode::{FullAccess, ReadOnly, Standard};
        let decision = match (subject.mode, action) {
            (_, Action::Unavailable(reason)) => Decision::Deny(reason.to_owned()),
            (_, Action::Read) => Decision::Allow,
            (Some(ReadOnly), _) => {
                Decision::Deny(format!("Read-only session refuses {}", resource.tool))
            }
            (Some(Standard), Action::Delegate) => Decision::Deny(
                "Delegation is unavailable in constrained sessions; run the tools directly".into(),
            ),
            (_, Action::ApprovalRequired) | (Some(Standard), Action::Write) => {
                Decision::RequiresApproval
            }
            (None | Some(FullAccess | Standard), _) => Decision::Allow,
        };
        let label = match &decision {
            Decision::Allow => "allow",
            Decision::Deny(_) => "deny",
            Decision::RequiresApproval => "approval",
        };
        session_permissions::record_decision(
            self.0,
            subject.id,
            subject.run,
            resource.tool,
            resource.digest,
            label,
        )
        .await?;
        Ok(decision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn decisions_are_recorded_only_in_the_authorizing_scope() -> Result<()> {
        let a = tempfile::tempdir()?;
        let b = tempfile::tempdir()?;
        let first = jeeves_state::open(&a.path().join("state.db")).await?;
        let second = jeeves_state::open(&b.path().join("state.db")).await?;
        for (db, action, expected) in [
            (&first, Action::Read, Decision::Allow),
            (&first, Action::Write, Decision::RequiresApproval),
            (
                &second,
                Action::Unavailable("disabled"),
                Decision::Deny("disabled".into()),
            ),
        ] {
            let decision = Security(db)
                .authorize(
                    Subject {
                        id: "same",
                        run: Some("same-run"),
                        mode: Some(PermissionMode::Standard),
                    },
                    action,
                    Resource {
                        tool: "same-tool",
                        digest: "arguments-digest",
                    },
                )
                .await?;
            assert_eq!(decision, expected);
        }
        for (db, expected) in [(&first, vec!["allow", "approval"]), (&second, vec!["deny"])] {
            let actual: Vec<String> = sqlx::query_scalar(
                "SELECT decision FROM authorization_decisions WHERE run_id='same-run' ORDER BY id",
            )
            .fetch_all(db)
            .await?;
            assert_eq!(actual, expected);
        }
        Ok(())
    }
}
