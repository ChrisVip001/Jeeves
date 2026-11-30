//! Product routing of one human message. The host supplies activated capability commands and executes the result.
pub mod completion_delivery;
pub mod delegation;
pub mod extension;
pub mod interaction;
pub mod pending_approvals;
pub mod responsibility;
pub mod responsibility_rpc;
pub mod schedule_output;
pub mod scheduler;
pub mod scheduler_rpc;
pub mod task_document;

pub use extension::DefaultAssistant;
pub use jeeves_engine_host::{
    AssistantExtension, AssistantHost, admin, connector_settings, connector_wait, control_lease,
    error, host, hosts, secrets, task_binding, task_dispatch, task_waits, wake, workbench,
};

#[cfg(test)]
pub mod completion_tests;

#[cfg(test)]
pub mod pending_approval_tests;

pub const MAIN_SESSION: &str = "jeeves-main";

pub struct Intake<'a> {
    pub message: &'a str,
    pub task_id: Option<&'a str>,
    pub channel: bool,
    pub attachments: bool,
    pub may_dispatch: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Approval<'a> {
    pub id: &'a str,
    pub version: i32,
    pub approved: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Route<'a, T> {
    Approval(Approval<'a>),
    PrivateDraft(&'a str),
    FollowUp(&'a str),
    Conversation { may_delegate: bool },
    CapabilityTask(T),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CapabilityMode<T> {
    Conversation,
    Task(T),
}

impl<'a> Intake<'a> {
    fn approval(&self) -> Result<Option<Approval<'a>>, String> {
        let mut words = self.message.split_whitespace();
        let approved = match words.next() {
            Some("approve" | "批准") => true,
            Some("deny" | "拒绝") => false,
            _ => return Ok(None),
        };
        let Some(id) = words.next().filter(|w| w.starts_with("ap-")) else {
            return Ok(None);
        };
        if !self.may_dispatch || self.channel {
            return Err("Use the owner main chat to answer this approval".into());
        }
        let version = words
            .next()
            .and_then(|v| v.strip_prefix('v'))
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|_| words.next().is_none())
            .ok_or("Include the exact request ID and version shown in the decision")?;
        Ok(Some(Approval {
            id,
            version,
            approved,
        }))
    }

    pub fn route<T>(
        &self,
        command: impl FnOnce() -> Option<Result<CapabilityMode<T>, String>>,
    ) -> Result<Route<'a, T>, String> {
        if let Some(answer) = self.approval()? {
            return Ok(Route::Approval(answer));
        }
        if let Some(mode) = command() {
            if self.channel || self.task_id.is_some() || self.attachments {
                return Err("Start this capability from a new request in private main chat".into());
            }
            if let CapabilityMode::Task(task) = mode? {
                if !self.may_dispatch {
                    return Err("Sender may not dispatch task work".into());
                }
                return Ok(Route::CapabilityTask(task));
            }
        }
        if self.task_id.is_some() && !self.may_dispatch {
            return Err("Sender may not dispatch task work".into());
        }
        let text = self.message.trim().trim_end_matches(['。', '.', '!', '！']);
        let command = [
            "刚才那个先别发，改成草稿",
            "先别发，改成草稿",
            "改成草稿",
            "hold the send and save a draft",
            "Hold off on sending that one. Make it a draft",
        ];
        if self.may_dispatch
            && command.iter().any(|cmd| {
                text == *cmd
                    || text.strip_suffix(cmd).is_some_and(|prefix| {
                        prefix.trim().starts_with("mail-") && prefix.split_whitespace().count() == 1
                    })
            })
        {
            if self.channel {
                return Err("Use the private main chat to review a mail envelope".into());
            }
            return Ok(Route::PrivateDraft(text));
        }
        Ok(self.task_id.map_or(
            Route::Conversation {
                may_delegate: self.may_dispatch,
            },
            Route::FollowUp,
        ))
    }
}

pub use interaction::{main_session, submit_main};
pub use workbench::narrow;
pub use workbench::{
    ActiveTurn, BuiltinTools, EventSink, FollowUp, Frame, Server, acknowledge_schedule,
    attach_scheduler, builtin_tools, enabled_tools, open, run_turn,
};

#[cfg(test)]
pub(crate) async fn boot_assistant(
    pool: sqlx::SqlitePool,
    settings: jeeves_config::Settings,
) -> Server {
    boot_assistant_fixture(pool, settings, |_| {}).await
}

#[cfg(test)]
pub(crate) async fn boot_assistant_fixture(
    pool: sqlx::SqlitePool,
    settings: jeeves_config::Settings,
    configure: impl FnOnce(&mut Server),
) -> Server {
    Server::boot_fixture(pool, settings, |server| {
        server.host.extension = std::sync::Arc::new(DefaultAssistant);
        configure(server);
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_capability_returns_its_own_task_contract() {
        let request = Intake {
            message: "Inspect a cabinet",
            task_id: None,
            channel: false,
            attachments: false,
            may_dispatch: true,
        };
        let command = || Some(Ok(CapabilityMode::Task(("Cabinet inventory", 3))));
        assert_eq!(
            request.route(command),
            Ok(Route::CapabilityTask(("Cabinet inventory", 3)))
        );
        let channel = Intake {
            channel: true,
            ..request
        };
        assert!(channel.route(command).is_err());
    }

    #[test]
    fn only_an_explicit_private_command_can_answer_an_approval() {
        let channel = Intake {
            message: "批准 ap-one v1",
            task_id: None,
            channel: true,
            attachments: false,
            may_dispatch: true,
        };
        assert!(channel.route::<()>(|| None).is_err());
        let private = Intake {
            channel: false,
            message: "告诉我‘批准 ap-one v1’是什么意思",
            ..channel
        };
        assert_eq!(
            private.route::<()>(|| None),
            Ok(Route::Conversation { may_delegate: true })
        );
    }
}
