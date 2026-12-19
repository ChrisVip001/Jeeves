//! Only the active command group and confirmed receipts for this turn need
//! durable writes between model decisions. Never replay a lost shell response.
use super::*;
use agent_kernel::{Dispatch, Environment, Status};
use agent_runtime::Store;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};

#[derive(Default, Serialize, Deserialize)]
struct Progress {
    turn: u64,
    text: String,
    entries: Vec<TranscriptEntry>,
    #[serde(default)]
    streamed: bool,
}

const REVIEW: &str = "Shell work was interrupted. Review the recorded commands and workspace before resetting the context or starting a new session. No command was retried.";

/// The session writer is held for the entire turn. Publish the first pending
/// command through Store so older clients and lost-file checks still block.
/// Subsequent records append once, avoiding a rewrite of every old preview.
pub(super) struct Journal {
    file: File,
    path: PathBuf,
    header: session::Stamp,
    length: u64,
}

impl Journal {
    pub(super) fn start(
        slot: &SessionSlot,
        text: &str,
        id: &str,
        command: &str,
    ) -> io::Result<Self> {
        let tmp = tempfile::NamedTempFile::new_in(
            slot.path.parent().ok_or(io::ErrorKind::InvalidInput)?,
        )?;
        let path = slot.path.with_file_name("progress.jsonl");
        let file = tmp.persist(&path)?;
        slot.progress()?.update(|p| {
            *p = Progress {
                turn: slot.stored.next_turn,
                text: text.to_owned(),
                entries: vec![pending(id, command)],
                streamed: true,
            };
            Ok(())
        })?;
        let header = session::stamp(
            slot.path
                .with_file_name("progress.json")
                .symlink_metadata()?,
        );
        Ok(Self {
            file,
            path,
            header,
            length: 0,
        })
    }

    fn append(&mut self, entry: TranscriptEntry) -> io::Result<()> {
        // A renamed/unlinked file descriptor still accepts writes. Never
        // authorize another effect if its journal would not survive a restart.
        use std::os::unix::fs::MetadataExt;
        let current = self.path.symlink_metadata()?;
        let file = self.file.metadata()?;
        if !current.is_file()
            || current.ino() != file.ino()
            || current.dev() != file.dev()
            || current.len() != self.length
            || session::stamp(self.path.with_extension("json").symlink_metadata()?) != self.header
        {
            return Err(invalid("Command journal changed during execution."));
        }
        let mut bytes = serde_json::to_vec(&entry)?;
        bytes.push(b'\n');
        self.file.write_all(&bytes)?;
        self.file.sync_all()?;
        self.length += bytes.len() as u64;
        Ok(())
    }

    pub(super) fn observed(&mut self, id: &str, output: &str) -> io::Result<()> {
        self.append(TranscriptEntry::Tool {
            id: id.into(),
            command: String::new(),
            status: "observed".into(),
            output: output.into(),
        })
    }
}

fn pending(id: &str, command: &str) -> TranscriptEntry {
    TranscriptEntry::Tool {
        id: id.into(),
        command: command.into(),
        status: "unconfirmed".into(),
        output: String::new(),
    }
}

fn read_receipts(path: &Path, entries: &mut Vec<TranscriptEntry>) -> io::Result<()> {
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid("Invalid command journal."));
    }
    for line in BufReader::new(File::open(path)?).lines() {
        let row: TranscriptEntry = serde_json::from_str(&line?)?;
        match (&row, entries.last_mut()) {
            (
                TranscriptEntry::Tool { status, .. },
                Some(TranscriptEntry::Tool { status: last, .. }),
            ) if status == "unconfirmed" && last == "observed" => entries.push(row),
            (
                TranscriptEntry::Tool {
                    id, status, output, ..
                },
                Some(TranscriptEntry::Tool {
                    id: prior,
                    status: last,
                    output: result,
                    ..
                }),
            ) if status == "observed" && last == "unconfirmed" && id == prior => {
                last.clone_from(status);
                result.clone_from(output);
            }
            _ => return Err(invalid("Inconsistent command journal.")),
        }
    }
    Ok(())
}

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
        let mut p = store.read().map_err(|e| e.to_string())?;
        if p.turn != self.stored.next_turn || p.entries.is_empty() {
            return Ok(Vec::new());
        }
        if p.streamed
            && read_receipts(&self.path.with_file_name("progress.jsonl"), &mut p.entries).is_err()
        {
            p.entries.push(TranscriptEntry::Error {
                message: "Incomplete command journal. Later effects may be unknown.".into(),
            });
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
            let streamed = store
                .update(|p| Ok(std::mem::take(p).streamed))
                .map_err(|e| e.to_string())?;
            if streamed {
                match std::fs::remove_file(self.path.with_file_name("progress.jsonl")) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
        }
        Ok(())
    }

    pub(super) async fn drive(
        &self,
        agent: &mut Agent<EventModel, GeneralEnv>,
        interrupt: &Interrupt,
        text: &str,
        journal: &mut Option<Journal>,
    ) -> Result<Result<Status, agent_kernel::Error<ModelError>>, String> {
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
            let mut observations = Vec::with_capacity(calls.len());
            for call in calls {
                if interrupt.flag.load(Ordering::SeqCst) && observations.is_empty() {
                    return Ok(agent.accept(Dispatch::Cancelled));
                }
                let command = call.arguments["command"].as_str().unwrap_or_default();
                let log = match journal {
                    Some(log) => {
                        log.append(pending(&call.id, command))
                            .map_err(|e| e.to_string())?;
                        log
                    }
                    None => journal.insert(
                        Journal::start(self, text, &call.id, command).map_err(|e| e.to_string())?,
                    ),
                };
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
                log.observed(&receipt.id, &receipt.output)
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

    fn session(root: &Path) -> io::Result<SessionSlot> {
        let path = root.join("case/session.json");
        let mut stored = StoredSession::default();
        stored.meta.id = "case".into();
        SessionSlot::create(stored, path.clone())?;
        SessionSlot::load(path)
    }

    #[test]
    fn a_live_writer_refuses_a_replaced_or_truncated_journal() -> io::Result<()> {
        for action in ["replace", "truncate", "header"] {
            let dir = tempfile::tempdir()?;
            let slot = session(dir.path())?;
            let mut log = Journal::start(&slot, "request", "1", "one")?;
            log.observed("1", "exit 0")?;
            match action {
                "replace" => {
                    std::fs::rename(&log.path, log.path.with_extension("backup"))?;
                    std::fs::write(&log.path, vec![b' '; log.length as usize])?;
                }
                "truncate" => log.file.set_len(0)?,
                _ => std::fs::write(log.path.with_extension("json"), "{")?,
            }
            assert!(log.append(pending("2", "two")).is_err());
            assert!(slot.ensure_settled().is_err());
        }
        Ok(())
    }

    #[test]
    fn journal_recovers_multiple_receipts_and_blocks_on_damage() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let slot = session(dir.path())?;
        let mut log = Journal::start(&slot, "request", "1", "one")?;
        log.observed("1", "exit 0\nreceived")?;
        log.append(pending("2", "two"))?;
        drop(log);
        let reopened = SessionSlot::load(slot.path.clone())?;
        let items = reopened.interrupted().unwrap();
        assert!(
            matches!(&items[1], TranscriptEntry::Tool { status, output, .. } if status == "observed" && output.ends_with("received"))
        );
        assert!(
            matches!(&items[2], TranscriptEntry::Tool { status, .. } if status == "unconfirmed")
        );
        assert!(reopened.ensure_settled().is_err());
        let path = slot.path.with_file_name("progress.jsonl");
        std::fs::write(&path, b"{torn")?;
        assert!(reopened.ensure_settled().is_err());
        assert!(reopened.interrupted().unwrap().iter().any(
            |e| matches!(e, TranscriptEntry::Error {message} if message.contains("Incomplete"))
        ));
        std::fs::remove_file(path)?;
        assert!(reopened.ensure_settled().is_err());
        reopened.clear_progress().unwrap();
        assert!(reopened.ensure_settled().is_ok());
        Ok(())
    }

    #[test]
    #[ignore = "progress journal scaling measurement, use release mode"]
    fn journal_measure() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let slot = session(dir.path())?;
        let now = std::time::Instant::now();
        let mut log = Journal::start(&slot, "request", "1", "cat file")?;
        for n in 1..=300 {
            let id = n.to_string();
            if n > 1 {
                log.append(pending(&id, "cat file"))?;
            }
            log.observed(&id, &"x".repeat(4096))?;
            if [10, 50, 100, 300].contains(&n) {
                let written = slot.path.with_file_name("progress.json").metadata()?.len()
                    + log.file.metadata()?.len();
                let t = std::time::Instant::now();
                assert_eq!(slot.interrupted().unwrap().len(), n + 2);
                println!(
                    "commands={n} written={written} elapsed_ms={} load_us={}",
                    now.elapsed().as_millis(),
                    t.elapsed().as_micros()
                );
                assert!(written < n as u64 * 4500);
            }
        }
        Ok(())
    }
}
