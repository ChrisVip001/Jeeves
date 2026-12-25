//! The account, its timers, pending events and outbox share one private SQLite
//! database, so a decision and everything it schedules commit together.
//! Events may run again after a crash. Handlers must recheck the account.
use super::{Overview, Receipt, work::ResultRecord};
use jeeves_runtime::{Store, storage};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior::Immediate, params,
};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Error, ErrorKind, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const VERSION: i64 = 2;
const SCHEMA: &str = "
CREATE TABLE records(
    section TEXT NOT NULL, key TEXT NOT NULL, body TEXT NOT NULL,
    PRIMARY KEY(section, key)) WITHOUT ROWID;
CREATE TABLE timers(
    subject TEXT PRIMARY KEY, revision INTEGER NOT NULL, due_at INTEGER NOT NULL,
    wake_at INTEGER NOT NULL, watch INTEGER NOT NULL) WITHOUT ROWID;
CREATE INDEX timers_wake ON timers(wake_at);
CREATE TABLE events(
    id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, subject TEXT NOT NULL,
    revision INTEGER NOT NULL, due_at INTEGER NOT NULL, created_at INTEGER NOT NULL,
    available_at INTEGER NOT NULL, attempts INTEGER NOT NULL DEFAULT 0,
    error TEXT, done_at INTEGER);
CREATE UNIQUE INDEX events_open ON events(kind, subject, revision, due_at) WHERE done_at IS NULL;
CREATE INDEX events_done ON events(done_at) WHERE done_at IS NOT NULL;
CREATE TABLE outbox(id INTEGER PRIMARY KEY, body TEXT NOT NULL);
";
const DELIVERIES: &str = "
CREATE TABLE deliveries(
    key TEXT PRIMARY KEY, body TEXT NOT NULL, created_at INTEGER NOT NULL,
    available_at INTEGER NOT NULL, attempts INTEGER NOT NULL DEFAULT 0,
    error TEXT, closed_at INTEGER, sent INTEGER NOT NULL DEFAULT 0) WITHOUT ROWID;
CREATE INDEX deliveries_open ON deliveries(available_at) WHERE closed_at IS NULL;
ALTER TABLE events ADD COLUMN payload TEXT;
";
/// Each entry of these maps is its own row. Other fields are stored whole.
const MAPS: [&str; 7] = [
    "preferences",
    "shares",
    "skills",
    "commitments",
    "work",
    "tasks",
    "task_devices",
];
const KEEP_DONE: i64 = 30 * 1440;
const MAX_BACKOFF: i64 = 5;

type Records = BTreeMap<(String, String), String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Compare a source or post a reminder. Safe to run again.
    Check,
    /// Run the approved response, or reconcile an interrupted one.
    Respond,
    /// Release a held session with the owner's reply from a phone.
    Decide,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Check => "check",
            Self::Respond => "respond",
            Self::Decide => "decide",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trigger {
    pub subject: String,
    pub revision: u64,
    pub due_at: i64,
}

#[derive(Clone, Debug)]
pub struct Event {
    pub id: i64,
    pub trigger: Trigger,
    pub payload: Option<String>,
    attempts: i64,
}

/// One outgoing message. The key makes queueing and sending it idempotent.
#[derive(Debug)]
pub struct Delivery {
    pub key: String,
    pub body: Value,
    attempts: i64,
}

pub enum Sent {
    Delivered,
    /// No longer worth sending, such as a decision settled at the desk.
    Dropped,
    Failed(String),
}

fn backoff(attempts: i64) -> i64 {
    (1_i64 << (attempts - 1).clamp(0, 3)).min(MAX_BACKOFF)
}

/// Rows to append when the current account change commits.
#[derive(Default)]
pub(super) struct Pending {
    last_notice: i64,
    receipts: Vec<Receipt>,
    responses: Vec<Trigger>,
}

impl Pending {
    pub fn post(&mut self, receipt: impl FnOnce(String) -> Receipt) -> String {
        let id = format!(
            "notice-{}",
            self.last_notice + 1 + self.receipts.len() as i64
        );
        self.receipts.push(receipt(id.clone()));
        id
    }

    pub fn respond(&mut self, trigger: Trigger) {
        self.responses.push(trigger);
    }
}

pub(crate) struct Ledger {
    path: PathBuf,
}

fn sql(error: rusqlite::Error) -> Error {
    match error.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase) => {
            Error::new(ErrorKind::InvalidData, error)
        }
        _ => Error::other(error),
    }
}

impl Ledger {
    fn marker(&self) -> PathBuf {
        self.path.with_added_extension("lock")
    }

    fn legacy(path: &Path) -> PathBuf {
        path.with_file_name("account.json")
    }

    /// Whether an account was ever created here, including one that is now lost.
    pub fn exists(path: &Path) -> io::Result<bool> {
        let legacy = Self::legacy(path);
        for file in [
            path.to_owned(),
            path.with_added_extension("lock"),
            legacy.clone(),
            legacy.with_added_extension("lock"),
        ] {
            if file.try_exists()? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let ledger = Self {
            path: std::path::absolute(path)?,
        };
        let ready = fs::metadata(ledger.marker()).is_ok_and(|meta| meta.len() > 0);
        if !ready {
            ledger.create()?;
        }
        ledger.connect()?;
        Ok(ledger)
    }

    /// The marker is written last. Once it exists, a missing or blank database
    /// is a lost account and must never be replaced with an empty one.
    fn create(&self) -> io::Result<()> {
        let parent = self
            .path
            .parent()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid account path"))?;
        storage::private_dir(parent)?;
        let mut marker = storage::private_file(&self.marker())?;
        marker.lock()?;
        if marker.metadata()?.len() > 0 {
            return Ok(());
        }
        storage::private_file(&self.path)?;
        let mut db = self.connection()?;
        let legacy = Self::legacy(&self.path);
        if legacy.try_exists()? || legacy.with_added_extension("lock").try_exists()? {
            // The JSON lock keeps an older service out until the file is retired.
            Store::<Value>::open(&legacy)?.inspect(|saved| {
                initialize(&mut db, saved)?;
                if legacy.try_exists()? {
                    fs::rename(&legacy, legacy.with_added_extension("migrated"))?;
                }
                Ok(())
            })?;
        } else {
            initialize(&mut db, &Value::Null)?;
        }
        File::open(parent)?.sync_all()?;
        marker.write_all(b"1")?;
        marker.sync_all()
    }

    fn connection(&self) -> io::Result<Connection> {
        storage::check_file(&self.path)?;
        let db = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(sql)?;
        db.busy_timeout(Duration::from_secs(30)).map_err(sql)?;
        db.execute_batch("PRAGMA synchronous=FULL; PRAGMA fullfsync=ON;")
            .map_err(sql)?;
        Ok(db)
    }

    fn connect(&self) -> io::Result<Connection> {
        if !self.path.try_exists()? {
            return Err(Error::new(
                ErrorKind::NotFound,
                "The account database is missing. Restore it before continuing.",
            ));
        }
        let mut db = self.connection()?;
        match version(&db)? {
            VERSION => Ok(db),
            1 => {
                let tx = db.transaction_with_behavior(Immediate).map_err(sql)?;
                if version(&tx)? == 1 {
                    tx.execute_batch(DELIVERIES).map_err(sql)?;
                    tx.pragma_update(None, "user_version", VERSION)
                        .map_err(sql)?;
                }
                tx.commit().map_err(sql)?;
                Ok(db)
            }
            found => Err(Error::new(
                ErrorKind::InvalidData,
                format!("Unsupported account database version {found}."),
            )),
        }
    }

    fn transact<R>(&self, f: impl FnOnce(&Transaction<'_>) -> io::Result<R>) -> io::Result<R> {
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(Immediate).map_err(sql)?;
        let result = f(&tx)?;
        tx.commit().map_err(sql)?;
        Ok(result)
    }

    pub fn read(&self) -> io::Result<Overview> {
        let mut db = self.connect()?;
        let tx = db.transaction().map_err(sql)?;
        load(&records(&tx)?)
    }

    /// Exclude writers across a bounded authorization check and read.
    pub fn inspect<R>(&self, f: impl FnOnce(&Overview) -> io::Result<R>) -> io::Result<R> {
        self.transact(|tx| f(&load(&records(tx)?)?))
    }

    /// An error in the callback rolls back every table.
    pub fn update<R>(&self, f: impl FnOnce(&mut Overview) -> io::Result<R>) -> io::Result<R> {
        self.transact(|tx| {
            let before = records(tx)?;
            let mut state = load(&before)?;
            state.pending.last_notice = last_notice(tx)?;
            let result = f(&mut state)?;
            save(tx, &before, state)?;
            Ok(result)
        })
    }

    pub fn receipts(&self) -> io::Result<Vec<Receipt>> {
        let db = self.connect()?;
        let mut query = db
            .prepare("SELECT body FROM outbox ORDER BY id")
            .map_err(sql)?;
        let rows = query
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(sql)?;
        rows.map(|body| Ok(serde_json::from_str(&body.map_err(sql)?)?))
            .collect()
    }

    pub fn fence(&self) -> io::Result<File> {
        storage::fence(&self.path)
    }

    /// Turn every due timer into an event. A timer stays until the account
    /// moves it, and an occurrence has at most one open event.
    pub fn enqueue_due(&self, now: i64) -> io::Result<()> {
        self.transact(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO events(kind, subject, revision, due_at, created_at, available_at)
                 SELECT 'check', subject, revision, due_at, ?1, ?1 FROM timers WHERE wake_at <= ?1
                 ORDER BY wake_at, subject",
                [now],
            )
            .map_err(sql)?;
            Ok(())
        })
    }

    pub fn watches(&self) -> io::Result<Vec<Trigger>> {
        let db = self.connect()?;
        let mut query = db
            .prepare("SELECT subject, revision, due_at FROM timers WHERE watch ORDER BY subject")
            .map_err(sql)?;
        query
            .query_map([], |row| trigger(row, 0))
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)
    }

    pub fn push(&self, kind: Kind, trigger: &Trigger, now: i64) -> io::Result<()> {
        self.transact(|tx| push(tx, kind, trigger, now))
    }

    /// Only the worker holding the fence calls this. The event stays open
    /// until it is settled, so a lost worker leaves it for the next one.
    pub fn claim(&self, kind: Kind, now: i64) -> io::Result<Option<Event>> {
        self.transact(|tx| {
            tx.query_row(
                "UPDATE events SET attempts = attempts + 1 WHERE id = (
                     SELECT id FROM events
                     WHERE done_at IS NULL AND kind = ?1 AND available_at <= ?2 ORDER BY id LIMIT 1)
                 RETURNING id, attempts, subject, revision, due_at, payload",
                params![kind.as_str(), now],
                |row| {
                    Ok(Event {
                        id: row.get(0)?,
                        attempts: row.get(1)?,
                        trigger: trigger(row, 2)?,
                        payload: row.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(sql)
        })
    }

    pub fn settle(&self, event: &Event, now: i64, error: Option<&Error>) -> io::Result<()> {
        self.transact(|tx| {
            if let Some(error) = error {
                tx.execute(
                    "UPDATE events SET available_at = ?2, error = ?3 WHERE id = ?1",
                    params![event.id, now + backoff(event.attempts), error.to_string()],
                )
                .map_err(sql)?;
            } else {
                tx.execute(
                    "UPDATE events SET done_at = ?2, error = NULL WHERE id = ?1",
                    params![event.id, now],
                )
                .map_err(sql)?;
                tx.execute(
                    "DELETE FROM events WHERE done_at < ?1",
                    [now.saturating_sub(KEEP_DONE)],
                )
                .map_err(sql)?;
            }
            Ok(())
        })
    }

    /// Record the owner's reply before acknowledging it. The first one wins.
    pub fn push_reply(&self, session: &str, payload: &str, now: i64) -> io::Result<bool> {
        self.transact(|tx| {
            let added = tx
                .execute(
                    "INSERT OR IGNORE INTO events
                     (kind, subject, revision, due_at, created_at, available_at, payload)
                     VALUES('decide', ?1, 0, 0, ?2, ?2, ?3)",
                    params![session, now, payload],
                )
                .map_err(sql)?;
            Ok(added > 0)
        })
    }

    pub fn deliver(&self, key: &str, body: &Value, now: i64, at: i64) -> io::Result<()> {
        self.transact(|tx| deliver(tx, key, body, now, at))
    }

    pub fn has_delivery(&self, key: &str) -> io::Result<bool> {
        self.connect()?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM deliveries WHERE key = ?1)",
                [key],
                |row| row.get(0),
            )
            .map_err(sql)
    }

    pub fn claim_delivery(&self, now: i64) -> io::Result<Option<Delivery>> {
        self.transact(|tx| {
            let row: Option<(String, String, i64)> = tx
                .query_row(
                    "UPDATE deliveries SET attempts = attempts + 1 WHERE key = (
                         SELECT key FROM deliveries WHERE closed_at IS NULL AND available_at <= ?1
                         ORDER BY created_at, key LIMIT 1)
                     RETURNING key, body, attempts",
                    [now],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()
                .map_err(sql)?;
            row.map(|(key, body, attempts)| {
                Ok(Delivery {
                    key,
                    body: serde_json::from_str(&body)?,
                    attempts,
                })
            })
            .transpose()
        })
    }

    pub fn settle_delivery(&self, item: &Delivery, now: i64, sent: &Sent) -> io::Result<()> {
        self.transact(|tx| {
            if let Sent::Failed(error) = sent {
                tx.execute(
                    "UPDATE deliveries SET available_at = ?2, error = ?3 WHERE key = ?1",
                    params![item.key, now + backoff(item.attempts), error],
                )
                .map_err(sql)?;
            } else {
                tx.execute(
                    "UPDATE deliveries SET closed_at = ?2, sent = ?3, error = NULL WHERE key = ?1",
                    params![item.key, now, matches!(sent, Sent::Delivered)],
                )
                .map_err(sql)?;
                tx.execute(
                    "DELETE FROM deliveries WHERE closed_at < ?1",
                    [now.saturating_sub(KEEP_DONE)],
                )
                .map_err(sql)?;
            }
            Ok(())
        })
    }

    /// A newly linked phone starts with the next message, not the backlog.
    pub fn drop_deliveries(&self, now: i64) -> io::Result<()> {
        self.transact(|tx| {
            tx.execute(
                "UPDATE deliveries SET closed_at = ?1 WHERE closed_at IS NULL",
                [now],
            )
            .map_err(sql)?;
            Ok(())
        })
    }

    /// Unsent messages and the most recent failure, for `jeeves feishu status`.
    pub fn delivery_status(&self) -> io::Result<(i64, Option<String>)> {
        self.connect()?
            .query_row(
                "SELECT count(*), max(error) FROM deliveries WHERE closed_at IS NULL",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(sql)
    }
}

fn deliver(tx: &Transaction<'_>, key: &str, body: &Value, now: i64, at: i64) -> io::Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO deliveries(key, body, created_at, available_at)
         VALUES(?1, ?2, ?3, ?4)",
        params![key, body.to_string(), now, at],
    )
    .map_err(sql)?;
    Ok(())
}

fn version(db: &Connection) -> io::Result<i64> {
    db.query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(sql)
}

fn initialize(db: &mut Connection, legacy: &Value) -> io::Result<()> {
    let tx = db.transaction_with_behavior(Immediate).map_err(sql)?;
    if version(&tx)? == 0 {
        tx.execute_batch(SCHEMA).map_err(sql)?;
        tx.execute_batch(DELIVERIES).map_err(sql)?;
        if let Value::Object(saved) = legacy {
            import(&tx, saved.clone())?;
        }
        tx.pragma_update(None, "user_version", VERSION)
            .map_err(sql)?;
    }
    tx.commit().map_err(sql)
}

fn import(tx: &Transaction<'_>, mut saved: Map<String, Value>) -> io::Result<()> {
    let receipts: Vec<Receipt> = saved
        .remove("inbox")
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    for (index, receipt) in receipts.iter().enumerate() {
        tx.execute(
            "INSERT INTO outbox(id, body) VALUES(?1, ?2)",
            params![index as i64 + 1, serde_json::to_string(receipt)?],
        )
        .map_err(sql)?;
    }
    let mut state: Overview = serde_json::from_value(Value::Object(saved))
        .map_err(|error| Error::new(ErrorKind::InvalidData, error))?;
    for (id, work) in &state.work {
        if let Some(check) = work.checks.last()
            && work.result.as_ref().is_some_and(ResultRecord::pending)
        {
            state.pending.responses.push(Trigger {
                subject: id.clone(),
                revision: check.revision,
                due_at: check.due_at,
            });
        }
    }
    state.pending.last_notice = last_notice(tx)?;
    save(tx, &Records::new(), state)
}

fn trigger(row: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<Trigger> {
    Ok(Trigger {
        subject: row.get(at)?,
        revision: row.get(at + 1)?,
        due_at: row.get(at + 2)?,
    })
}

fn push(tx: &Transaction<'_>, kind: Kind, trigger: &Trigger, now: i64) -> io::Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO events(kind, subject, revision, due_at, created_at, available_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?5)",
        params![
            kind.as_str(),
            trigger.subject,
            trigger.revision,
            trigger.due_at,
            now
        ],
    )
    .map_err(sql)?;
    Ok(())
}

fn last_notice(tx: &Transaction<'_>) -> io::Result<i64> {
    tx.query_row("SELECT coalesce(max(id), 0) FROM outbox", [], |row| {
        row.get(0)
    })
    .map_err(sql)
}

fn records(tx: &Transaction<'_>) -> io::Result<Records> {
    let mut query = tx
        .prepare("SELECT section, key, body FROM records")
        .map_err(sql)?;
    query
        .query_map([], |row| Ok(((row.get(0)?, row.get(1)?), row.get(2)?)))
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)
}

fn load(records: &Records) -> io::Result<Overview> {
    let mut root = Map::new();
    for ((section, key), body) in records {
        let body = serde_json::from_str(body)?;
        if section.is_empty() {
            root.insert(key.clone(), body);
        } else {
            root.entry(section)
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .ok_or(ErrorKind::InvalidData)?
                .insert(key.clone(), body);
        }
    }
    serde_json::from_value(Value::Object(root))
        .map_err(|error| Error::new(ErrorKind::InvalidData, error))
}

fn split(state: &Overview) -> io::Result<Records> {
    let mut records = Records::new();
    let Value::Object(root) = serde_json::to_value(state)? else {
        return Err(ErrorKind::InvalidData.into());
    };
    for (field, value) in root {
        match value {
            Value::Object(entries) if MAPS.contains(&field.as_str()) => {
                for (key, body) in entries {
                    records.insert((field.clone(), key), body.to_string());
                }
            }
            value => {
                records.insert((String::new(), field), value.to_string());
            }
        }
    }
    Ok(records)
}

/// Write only the rows that changed, then rebuild the timers they own.
fn save(tx: &Transaction<'_>, before: &Records, mut state: Overview) -> io::Result<()> {
    let after = split(&state)?;
    let mut touched = BTreeSet::new();
    let changed = after
        .iter()
        .filter(|(key, body)| before.get(*key) != Some(*body));
    for ((section, key), body) in changed {
        tx.execute(
            "INSERT OR REPLACE INTO records(section, key, body) VALUES(?1, ?2, ?3)",
            params![section, key, body],
        )
        .map_err(sql)?;
        if matches!(section.as_str(), "commitments" | "work") {
            touched.insert(key);
        }
    }
    for (section, key) in before.keys().filter(|key| !after.contains_key(*key)) {
        tx.execute(
            "DELETE FROM records WHERE section = ?1 AND key = ?2",
            [section, key],
        )
        .map_err(sql)?;
        if matches!(section.as_str(), "commitments" | "work") {
            touched.insert(key);
        }
    }
    for id in touched {
        let timer = state
            .commitments
            .get(id)
            .zip(state.work.get(id))
            .filter(|(item, _)| item.cadence().is_some())
            .and_then(|(item, work)| Some((item, item.next_check?, work.options.on_change)));
        if let Some((item, wake_at, watch)) = timer {
            tx.execute(
                "INSERT OR REPLACE INTO timers(subject, revision, due_at, wake_at, watch)
                 VALUES(?1, ?2, ?3, ?4, ?5)",
                params![id, item.revision, item.due_at, wake_at, watch],
            )
            .map_err(sql)?;
        } else {
            tx.execute("DELETE FROM timers WHERE subject = ?1", [id])
                .map_err(sql)?;
        }
    }
    let now = state.now;
    let Pending {
        last_notice,
        receipts,
        responses,
    } = std::mem::take(&mut state.pending);
    for (id, receipt) in (last_notice + 1..).zip(receipts) {
        tx.execute(
            "INSERT INTO outbox(id, body) VALUES(?1, ?2)",
            params![id, serde_json::to_string(&receipt)?],
        )
        .map_err(sql)?;
        let body = json!({"kind": "notice", "text": receipt.message});
        deliver(tx, &receipt.id, &body, now, now)?;
    }
    for trigger in responses {
        push(tx, Kind::Respond, &trigger, now)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{Account, Status, work::Options};
    use super::*;
    use crate::task::Goal;

    fn reminder(owner: &Account, id: &str, due_at: i64) -> io::Result<()> {
        let goal = Goal::new(id, 1, owner.owner(), "Review")?;
        owner.follow(goal, None, None, Options::default(), due_at, 1)
    }

    #[test]
    fn a_lost_worker_leaves_its_event_for_the_next_one_without_a_second_effect() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("account.db");
        let owner = Account::open(&path, "owner")?;
        reminder(&owner, "a", 10)?;
        reminder(&owner, "later", 20)?;
        for _ in 0..3 {
            owner.enqueue_due(10)?;
        }
        let run = |owner: &Account, event: &Event| {
            let at = &event.trigger;
            owner.check_work(&at.subject, at.revision, at.due_at, 10, |_, _| panic!())
        };
        // Stop before the effect, then between the effect and its settlement.
        let first = owner.claim_event(Kind::Check, 10)?.unwrap();
        let owner = Account::open(&path, "owner")?;
        let second = owner.claim_event(Kind::Check, 10)?.unwrap();
        assert_eq!((first.id, second.attempts), (second.id, 2));
        assert!(run(&owner, &second)?);
        let owner = Account::open(&path, "owner")?;
        owner.enqueue_due(10)?;
        let third = owner.claim_event(Kind::Check, 10)?.unwrap();
        assert_eq!(third.id, first.id);
        assert!(!run(&owner, &third)?);
        owner.settle_event(&third, 10, None)?;
        owner.enqueue_due(10)?;
        assert!(owner.claim_event(Kind::Check, 10)?.is_none());
        assert_eq!(owner.outbox()?.len(), 1);
        assert_eq!(owner.query("a")?.status, Status::Delivered);
        Ok(())
    }

    #[test]
    fn deliveries_queue_once_retry_later_and_start_fresh_after_linking() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let owner = Account::open(dir.path().join("account.db"), "owner")?;
        let ledger = owner.deliveries();
        let body = json!({"kind":"notice", "text":"hi"});
        ledger.deliver("a", &body, 10, 10)?;
        ledger.deliver("a", &body, 11, 11)?;
        let first = ledger.claim_delivery(10)?.unwrap();
        ledger.settle_delivery(&first, 10, &Sent::Failed("offline".into()))?;
        assert!(ledger.claim_delivery(10)?.is_none());
        assert_eq!(ledger.delivery_status()?, (1, Some("offline".into())));
        // A lost worker never settles, so the next one sends the same key.
        assert_eq!(ledger.claim_delivery(11)?.unwrap().key, "a");
        let again = ledger.claim_delivery(11)?.unwrap();
        ledger.settle_delivery(&again, 11, &Sent::Delivered)?;
        ledger.deliver("a", &body, 12, 12)?;
        assert!(ledger.claim_delivery(12)?.is_none());
        ledger.deliver("b", &body, 12, 12)?;
        ledger.drop_deliveries(12)?;
        assert!(ledger.claim_delivery(12)?.is_none());

        assert!(ledger.push_reply("s", "first", 12)?);
        assert!(!ledger.push_reply("s", "second", 12)?);
        let event = owner.claim_event(Kind::Decide, 12)?.unwrap();
        assert_eq!(event.payload.as_deref(), Some("first"));
        Ok(())
    }

    #[test]
    fn a_version_one_account_upgrades_in_place() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("account.db");
        reminder(&Account::open(&path, "owner")?, "a", 10)?;
        let db = Connection::open(&path).map_err(sql)?;
        db.execute_batch(
            "DROP TABLE deliveries; ALTER TABLE events DROP COLUMN payload; PRAGMA user_version = 1;",
        )
        .map_err(sql)?;
        drop(db);
        let owner = Account::open(&path, "owner")?;
        owner.enqueue_due(10)?;
        assert!(owner.claim_event(Kind::Check, 10)?.is_some());
        assert_eq!(owner.deliveries().delivery_status()?, (0, None));
        Ok(())
    }

    #[test]
    fn failed_events_back_off_without_blocking_others_or_queueing_twice() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let owner = Account::open(dir.path().join("account.db"), "owner")?;
        reminder(&owner, "a", 10)?;
        reminder(&owner, "b", 11)?;
        owner.enqueue_due(11)?;
        let mut now = 11;
        for delay in [1, 2, 4, 5, 5] {
            let event = owner.claim_event(Kind::Check, now)?.unwrap();
            assert_eq!(event.trigger.subject, "a");
            owner.settle_event(&event, now, Some(&ErrorKind::Other.into()))?;
            owner.enqueue_due(now)?;
            if delay == 1 {
                let other = owner.claim_event(Kind::Check, now)?.unwrap();
                assert_eq!(other.trigger.subject, "b");
                assert!(owner.check_work("b", 1, 11, now, |_, _| panic!())?);
                owner.settle_event(&other, now, None)?;
            }
            assert!(owner.claim_event(Kind::Check, now + delay - 1)?.is_none());
            now += delay;
        }
        Ok(())
    }

    #[test]
    fn rejected_changes_leave_no_records_timers_or_events() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let owner = Account::open(dir.path().join("account.db"), "owner")?;
        reminder(&owner, "a", 10)?;
        let rejected: io::Result<()> = owner.store.update(|state| {
            state.commitments.get_mut("a").unwrap().next_check = Some(2);
            state.pending.respond(Trigger {
                subject: "a".into(),
                revision: 1,
                due_at: 10,
            });
            Err(ErrorKind::PermissionDenied.into())
        });
        assert!(rejected.is_err());
        owner.enqueue_due(9)?;
        assert!(owner.claim_event(Kind::Check, 9)?.is_none());
        assert!(owner.claim_event(Kind::Respond, 9)?.is_none());
        assert_eq!(owner.query("a")?.next_check, Some(10));
        Ok(())
    }
}
