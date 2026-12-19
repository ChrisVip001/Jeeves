//! Only the active command group and confirmed receipts for this turn need
//! durable writes between model decisions. Never replay a lost shell response.
use super::*;
use agent_kernel::{Dispatch, Environment, Status};
use agent_runtime::Store;

#[derive(Default, Serialize, Deserialize)]
struct Progress {
    turn: u64,
    text: String,
    entries: Vec<TranscriptEntry>,
}

const REVIEW: &str = "Shell work was interrupted. Review the recorded commands and workspace before resetting the context or starting a new session. No command was retried.";

impl SessionSlot {
    fn progress(&self) -> io::Result<Store<Progress>> {
        Store::open(self.path.with_file_name("progress.json"))
    }

    // Store's lock remembers if a document was ever published. A missing
    // journal beside an existing lock must go through Store's loss check.
    fn existing_progress(&self) -> io::Result<Option<Store<Progress>>> {
        let path = self.path.with_file_name("progress.json");
        if path.try_exists()? || path.with_added_extension("lock").try_exists()? {
            self.progress().map(Some)
        } else {
            Ok(None)
        }
    }

    pub(super) fn interrupted(&self) -> Result<Vec<TranscriptEntry>, String> {
        let Some(store) = self.existing_progress().map_err(|e| e.to_string())? else {
            return Ok(Vec::new());
        };
        let p = store.read().map_err(|e| e.to_string())?;
        if p.turn != self.stored.next_turn || p.entries.is_empty() {
            return Ok(Vec::new());
        }
        let mut entries = vec![TranscriptEntry::User { text: p.text }];
        entries.extend(p.entries);
        entries.push(TranscriptEntry::Error {
            message: REVIEW.into(),
        });
        Ok(entries)
    }

    pub(super) fn ensure_settled(&self) -> Result<(), String> {
        if self
            .stored
            .state
            .as_ref()
            .is_some_and(|state| state["phase"].get("Waiting").is_some())
            || !self.interrupted()?.is_empty()
        {
            return Err(REVIEW.into());
        }
        Ok(())
    }

    pub(super) fn clear_progress(&self) -> Result<(), String> {
        if let Some(store) = self.existing_progress().map_err(|e| e.to_string())? {
            store
                .update(|p| {
                    *p = Progress::default();
                    Ok(())
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub(super) async fn drive(
        &self,
        agent: &mut Agent<EventModel, GeneralEnv>,
        interrupt: &Interrupt,
        text: &str,
    ) -> Result<Result<Status, agent_kernel::Error<ModelError>>, String> {
        let mut journal = None;
        while agent.status() == Status::Ready {
            agent.collect_input();
            let decision = tokio::select! {
                biased;
                _ = interrupt.wait() => return Ok(Ok(agent.cancel())),
                result = agent.decide() => result,
            };
            if let Err(e) = decision {
                return Ok(Err(e));
            }
            let Some((env, calls)) = agent.pending_group() else {
                continue;
            };
            if journal.is_none() {
                journal = Some(self.progress().map_err(|e| e.to_string())?);
            }
            let store = journal.as_ref().unwrap();
            let mut observations = Vec::with_capacity(calls.len());
            for call in calls {
                if interrupt.flag.load(Ordering::SeqCst) && observations.is_empty() {
                    return Ok(agent.accept(Dispatch::Cancelled));
                }
                store
                    .update(|p| {
                        if p.turn != self.stored.next_turn || p.entries.is_empty() {
                            *p = Progress {
                                turn: self.stored.next_turn,
                                text: text.into(),
                                entries: vec![],
                            };
                        }
                        p.entries.push(TranscriptEntry::Tool {
                            id: call.id.clone(),
                            command: call.arguments["command"]
                                .as_str()
                                .unwrap_or_default()
                                .into(),
                            status: "unconfirmed".into(),
                            output: String::new(),
                        });
                        Ok(())
                    })
                    .map_err(|e| e.to_string())?;
                let result = tokio::select! {
                    biased;
                    _ = interrupt.wait() => return Ok(Ok(Status::Waiting)),
                    result = env.dispatch(std::slice::from_ref(call)) => result,
                };
                let Dispatch::Complete(mut group) = result else {
                    return Ok(Ok(Status::Waiting));
                };
                if group.len() != 1 || group[0].id != call.id {
                    return Ok(Ok(Status::Waiting));
                }
                let receipt = group.pop().unwrap();
                store
                    .update(|p| {
                        let Some(TranscriptEntry::Tool {
                            id, status, output, ..
                        }) = p.entries.last_mut()
                        else {
                            return Err(io::ErrorKind::InvalidData.into());
                        };
                        if id != &receipt.id || p.turn != self.stored.next_turn {
                            return Err(io::ErrorKind::InvalidData.into());
                        }
                        *status = "observed".into();
                        *output = receipt.output.clone();
                        Ok(())
                    })
                    .map_err(|e| e.to_string())?;
                observations.push(receipt);
            }
            if let Err(e) = agent.accept(Dispatch::Complete(observations)) {
                return Ok(Err(e));
            }
        }
        Ok(Ok(agent.status()))
    }
}

pub(super) fn status(
    result: Result<Status, agent_kernel::Error<ModelError>>,
) -> Result<&'static str, String> {
    match result {
        Ok(Status::Answered) => Ok("completed"),
        Ok(Status::NoText) => Ok("no_text"),
        Ok(Status::Cancelled) => Ok("cancelled"),
        Ok(Status::Waiting) => Err(REVIEW.into()),
        Ok(Status::Ready) => Err("unfinished decision".into()),
        Err(error) => Err(match error {
            agent_kernel::Error::Model(error) => model_error_text(error),
            agent_kernel::Error::InvalidInput => "invalid model input".into(),
            agent_kernel::Error::InvalidCall => "model made an invalid tool call".into(),
            agent_kernel::Error::EmptyReply => "model returned an empty reply".into(),
            agent_kernel::Error::InvalidResults => "tool results did not match the call".into(),
            agent_kernel::Error::NotWaiting => "session state was not waiting".into(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lost_journal_or_unconfirmed_command_cannot_be_treated_as_idle() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("case/session.json");
        let mut stored = StoredSession::default();
        stored.meta.id = "case".into();
        SessionSlot::create(stored, path.clone())?;
        let slot = SessionSlot::load(path.clone())?;
        assert!(slot.ensure_settled().is_ok());
        slot.progress()?.update(|p| {
            p.turn = slot.stored.next_turn;
            p.text = "request".into();
            p.entries.push(TranscriptEntry::Tool {
                id: "call".into(),
                command: "example".into(),
                status: "unconfirmed".into(),
                output: String::new(),
            });
            Ok(())
        })?;
        let reopened = SessionSlot::load(path.clone())?;
        assert_eq!(reopened.interrupted().unwrap().len(), 3);
        assert!(reopened.ensure_settled().is_err());
        std::fs::rename(
            path.with_file_name("progress.json"),
            path.with_file_name("backup"),
        )?;
        assert!(reopened.ensure_settled().is_err());
        assert!(reopened.clear_progress().is_err());
        Ok(())
    }
}
