//! Only the active command group and confirmed receipts for this turn need
//! durable writes between model decisions. Never replay a lost shell response.
use super::*;

use jeeves_runtime::Store;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};

#[derive(Default, Serialize, Deserialize)]
struct Progress {
    turn: u64,
    text: String,
    entries: Vec<CommandRecord>,
    #[serde(default)]
    streamed: bool,
}

pub(super) const REVIEW: &str = "Shell work was interrupted. Review the recorded commands and workspace before resetting the context or starting a new session. No command was retried.";

// Keep the original tool entry envelope for readers of progress.json[l].
// Only this storage boundary interprets pre-outcome records.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename = "tool")]
struct CommandRecord {
    id: String,
    command: String,
    status: String,
    output: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    outcome: Option<CommandOutcome>,
}

impl CommandRecord {
    fn pending(id: &str, command: &str) -> Self {
        Self {
            id: id.into(),
            command: command.into(),
            status: "unconfirmed".into(),
            output: String::new(),
            outcome: None,
        }
    }

    fn outcome(&self) -> CommandOutcome {
        if self.status != "observed" {
            return CommandOutcome::Unconfirmed;
        }
        self.outcome.unwrap_or_else(|| {
            let first = self.output.lines().next().unwrap_or_default();
            if let Some(code) = first.strip_prefix("exit ").and_then(|x| x.parse().ok()) {
                CommandOutcome::Exit(code)
            } else if let Some(sec) = first
                .strip_prefix("timed out after ")
                .and_then(|x| x.strip_suffix('s'))
                .and_then(|x| x.parse().ok())
            {
                CommandOutcome::TimedOut(sec)
            } else if first == "Blocked by pre_bash hook."
                || first.starts_with("Blocked by pre_bash hook: ")
            {
                CommandOutcome::Blocked
            } else if first == "no exit code" {
                CommandOutcome::NoExitCode
            } else {
                CommandOutcome::Unconfirmed
            }
        })
    }
}

/// Open lazily so a text-only turn does not touch the command log.
pub(crate) struct Journal {
    path: PathBuf,
    turn: u64,
    text: String,
    log: Option<Log>,
    active: Option<String>,
    pub(crate) outcomes: Vec<CommandOutcome>,
}

impl Journal {
    pub(crate) fn new(path: PathBuf, turn: u64, text: &str) -> Self {
        Self {
            path,
            turn,
            text: text.into(),
            log: None,
            active: None,
            outcomes: Vec::new(),
        }
    }

    pub(crate) fn begin(&mut self, id: &str, command: &str) -> io::Result<()> {
        if id.trim().is_empty() || self.active.is_some() {
            return Err(invalid(
                "Cannot start another command without a paired receipt.",
            ));
        }
        let record = CommandRecord::pending(id, command);
        if let Some(log) = self.log.as_mut() {
            log.append(record)?;
        } else {
            self.log = Some(Log::start(&self.path, self.turn, &self.text, record)?);
        }
        self.active = Some(id.to_owned());
        self.outcomes.push(CommandOutcome::Unconfirmed);
        Ok(())
    }

    pub(crate) fn observed(
        &mut self,
        id: &str,
        output: &str,
        outcome: CommandOutcome,
    ) -> io::Result<()> {
        if self.active.as_deref() != Some(id) || outcome == CommandOutcome::Unconfirmed {
            return Err(invalid("No matching command intent."));
        }
        let last = self
            .outcomes
            .last_mut()
            .ok_or(io::ErrorKind::InvalidInput)?;
        self.log
            .as_mut()
            .ok_or(io::ErrorKind::InvalidInput)?
            .append(CommandRecord {
                id: id.into(),
                command: String::new(),
                status: "observed".into(),
                output: output.into(),
                outcome: Some(outcome),
            })?;
        *last = outcome;
        self.active = None;
        Ok(())
    }
}

/// The session writer is held for the entire turn. Publish the first pending
/// command through Store so older clients and lost-file checks still block.
/// Subsequent records append once, avoiding a rewrite of every old preview.
struct Log {
    file: File,
    path: PathBuf,
    header: session::Stamp,
    length: u64,
}

impl Log {
    fn start(session: &Path, turn: u64, text: &str, record: CommandRecord) -> io::Result<Self> {
        let tmp =
            tempfile::NamedTempFile::new_in(session.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        let path = session.with_file_name("progress.jsonl");
        let file = tmp.persist(&path)?;
        let progress = session.with_file_name("progress.json");
        Store::<Progress>::open(&progress)?.update(|p| {
            *p = Progress {
                turn,
                text: text.into(),
                entries: vec![record],
                streamed: true,
            };
            Ok(())
        })?;
        let header = session::stamp(progress.symlink_metadata()?);
        Ok(Self {
            file,
            path,
            header,
            length: 0,
        })
    }

    fn append(&mut self, entry: CommandRecord) -> io::Result<()> {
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
}

fn read_receipts(path: &Path, entries: &mut Vec<CommandRecord>) -> io::Result<()> {
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid("Invalid command journal."));
    }
    for line in BufReader::new(File::open(path)?).lines() {
        let row: CommandRecord = serde_json::from_str(&line?)?;
        let last = entries.last_mut().ok_or(io::ErrorKind::InvalidData)?;
        match (last.status.as_str(), row.status.as_str()) {
            ("observed", "unconfirmed") if row.outcome.is_none() => entries.push(row),
            ("unconfirmed", "observed") if row.id == last.id => {
                last.status = row.status;
                last.output = row.output;
                last.outcome = row.outcome;
            }
            _ => return Err(invalid("Inconsistent command journal.")),
        }
    }
    Ok(())
}

impl SessionSlot {
    pub(super) fn journal(&self, text: &str) -> Journal {
        Journal::new(self.path.clone(), self.stored.next_turn, text)
    }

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
        self.interrupted_work().map(|(entries, _)| entries)
    }

    pub(super) fn interrupted_work(
        &self,
    ) -> Result<(Vec<TranscriptEntry>, Vec<CommandOutcome>), String> {
        let Some(store) = self.existing_progress().map_err(|e| e.to_string())? else {
            return Ok(Default::default());
        };
        let mut p = store.read().map_err(|e| e.to_string())?;
        if p.turn != self.stored.next_turn || p.entries.is_empty() {
            return Ok(Default::default());
        }
        let damaged = p.streamed
            && read_receipts(&self.path.with_file_name("progress.jsonl"), &mut p.entries).is_err();
        let mut entries = vec![TranscriptEntry::User { text: p.text }];
        let mut outcomes = Vec::with_capacity(p.entries.len());
        for row in p.entries {
            let outcome = row.outcome();
            outcomes.push(outcome);
            entries.push(TranscriptEntry::Tool {
                id: row.id,
                command: row.command,
                status: outcome.to_string(),
                output: row.output,
            });
        }
        if damaged {
            entries.push(TranscriptEntry::Error {
                message: "Incomplete command journal. Later effects may be unknown.".into(),
            });
        }
        entries.push(TranscriptEntry::Error {
            message: REVIEW.into(),
        });
        Ok((entries, outcomes))
    }

    pub(super) fn ensure_settled(&self) -> Result<(), String> {
        if self.stored.decision.is_some() {
            return Err("Resolve the pending decision first.".into());
        }
        if self
            .stored
            .state
            .as_ref()
            .is_some_and(|state| state.status() == jeeves_kernel::Status::Waiting)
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
            p.entries.push(CommandRecord::pending("call", "example"));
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
    fn only_a_matching_confirmed_receipt_closes_an_intent() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let slot = session(dir.path())?;
        let mut log = slot.journal("request");
        log.begin("a", "one")?;
        assert!(log.begin("b", "two").is_err());
        assert!(log.observed("b", "", CommandOutcome::Exit(0)).is_err());
        assert!(log.observed("a", "", CommandOutcome::Unconfirmed).is_err());
        assert_eq!(log.outcomes, [CommandOutcome::Unconfirmed]);
        log.observed("a", "exit 7", CommandOutcome::Exit(7))?;
        assert!(
            log.observed("a", "exit 0", CommandOutcome::Exit(0))
                .is_err()
        );
        assert_eq!(
            slot.interrupted_work().unwrap().1,
            [CommandOutcome::Exit(7)]
        );
        Ok(())
    }

    #[test]
    fn a_live_writer_refuses_a_replaced_or_truncated_journal() -> io::Result<()> {
        for action in ["replace", "truncate", "header"] {
            let dir = tempfile::tempdir()?;
            let slot = session(dir.path())?;
            let mut log = slot.journal("request");
            log.begin("1", "one")?;
            log.observed("1", "exit 0", CommandOutcome::Exit(0))?;
            let log = log.log.as_mut().unwrap();
            match action {
                "replace" => {
                    std::fs::rename(&log.path, log.path.with_extension("backup"))?;
                    std::fs::write(&log.path, vec![b' '; log.length as usize])?;
                }
                "truncate" => log.file.set_len(0)?,
                _ => std::fs::write(log.path.with_extension("json"), "{")?,
            }
            assert!(log.append(CommandRecord::pending("2", "two")).is_err());
            assert!(slot.ensure_settled().is_err());
        }
        Ok(())
    }

    #[test]
    fn journal_recovers_multiple_receipts_and_blocks_on_damage() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let slot = session(dir.path())?;
        let mut log = slot.journal("request");
        log.begin("1", "one")?;
        log.observed("1", "exit 0\nreceived", CommandOutcome::Exit(0))?;
        log.begin("2", "two")?;
        drop(log);
        let reopened = SessionSlot::load(slot.path.clone())?;
        let items = reopened.interrupted().unwrap();
        assert!(
            matches!(&items[1], TranscriptEntry::Tool { status, output, .. } if status == "exit 0" && output.ends_with("received"))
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
    fn structured_results_outrank_text_and_legacy_unknowns_remain_unconfirmed() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let slot = session(dir.path())?;
        let mut log = slot.journal("request");
        log.begin("1", "one")?;
        log.observed("1", "exit 0\nnot authoritative", CommandOutcome::Exit(7))?;
        assert_eq!(
            slot.interrupted_work().unwrap().1,
            [CommandOutcome::Exit(7)]
        );
        drop(log);
        // The old stream carried the command result in the output only.
        let records = [
            json!({"kind":"tool","id":"1","command":"","status":"observed","output":"exit 9\nerror"}),
            json!({"kind":"tool","id":"2","command":"two","status":"unconfirmed","output":""}),
            json!({"kind":"tool","id":"2","command":"","status":"observed","output":"unknown"}),
        ];
        let data = records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(slot.path.with_file_name("progress.jsonl"), data)?;
        assert_eq!(
            slot.interrupted_work().unwrap().1,
            [CommandOutcome::Exit(9), CommandOutcome::Unconfirmed]
        );
        assert!(slot.ensure_settled().is_err());
        Ok(())
    }

    #[test]
    #[ignore = "progress journal scaling measurement, use release mode"]
    fn journal_measure() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let slot = session(dir.path())?;
        let now = std::time::Instant::now();
        let mut log = slot.journal("request");
        for n in 1..=300 {
            let id = n.to_string();
            log.begin(&id, "cat file")?;
            log.observed(&id, &"x".repeat(4096), CommandOutcome::Exit(0))?;
            if [10, 50, 100, 300].contains(&n) {
                let written = slot.path.with_file_name("progress.json").metadata()?.len()
                    + log.log.as_ref().unwrap().file.metadata()?.len();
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
