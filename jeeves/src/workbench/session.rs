//! Session files are shared by CLI, Desktop, Web and ACP processes. The
//! per-session file lock is held across a turn; other readers see an atomic file.
use super::*;
use jeeves_runtime::Store;
use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;
use std::sync::OnceLock;

static QUEUE_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();

fn queue_lock(path: &Path) -> Arc<Mutex<()>> {
    QUEUE_LOCKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .entry(path.to_owned())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

fn read_queues_file(path: &Path) -> QueuesFile {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn can_remove(queue: &[String], text: &str) -> bool {
    if text.is_empty() {
        !queue.is_empty()
    } else {
        queue.iter().any(|item| item.trim() == text)
    }
}

fn remove_queued(queue: &mut Vec<String>, text: &str) -> bool {
    if !can_remove(queue, text) {
        return false;
    }
    if text.is_empty() {
        queue.pop();
    } else if let Some(at) = queue.iter().rposition(|item| item.trim() == text) {
        queue.remove(at);
    }
    true
}

#[derive(Default, Serialize, Deserialize)]
struct QueuesFile {
    #[serde(default)]
    steer: Vec<String>,
    #[serde(default)]
    pending: Vec<String>,
}

pub(super) type Stamp = (u64, u64, i64, i64);
pub(super) fn stamp(metadata: fs::Metadata) -> Stamp {
    (
        metadata.ino(),
        metadata.len(),
        metadata.mtime(),
        metadata.mtime_nsec(),
    )
}

/// Search only the user-visible transcript projection: user messages and
/// assistant replies. Tool receipts, command text and internal state never match.
fn visible_match_line(stored: &StoredSession, needle: &str) -> Option<String> {
    for entry in &stored.transcript {
        let text = match entry {
            TranscriptEntry::User { text } | TranscriptEntry::Assistant { text } => text,
            _ => continue,
        };
        for line in text.lines() {
            if line.to_lowercase().contains(needle) {
                return Some(line.chars().take(400).collect());
            }
        }
    }
    None
}

pub(super) struct SessionSlot {
    pub(super) stored: StoredSession,
    pub(super) path: PathBuf,
    stamp: Option<Stamp>,
}

impl SessionSlot {
    pub(super) fn create(stored: StoredSession, path: PathBuf) -> io::Result<()> {
        fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        Self {
            stored,
            path,
            stamp: None,
        }
        .save()
    }
    pub(super) fn load(path: PathBuf) -> io::Result<Self> {
        if !path
            .parent()
            .ok_or(io::ErrorKind::InvalidInput)?
            .symlink_metadata()?
            .is_dir()
            || !path.symlink_metadata()?.is_file()
        {
            return Err(invalid("session path must not be a link"));
        }
        let mut file = File::open(&path)?;
        let stamp = stamp(file.metadata()?);
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut bytes)?;
        let mut stored: StoredSession = serde_json::from_slice(&bytes)?;
        if path.parent().and_then(Path::file_name) != Some(std::ffi::OsStr::new(&stored.meta.id)) {
            return Err(invalid("session ID does not match its directory"));
        }
        if stored
            .state
            .iter()
            .chain(stored.checkpoints.iter().filter_map(|cp| cp.state.as_ref()))
            .any(|s| !s.valid_history())
        {
            return Err(invalid("session has unpaired command receipts"));
        }
        stored.load_images(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        Ok(Self {
            stored,
            path,
            stamp: Some(stamp),
        })
    }
    pub(super) fn refresh(&mut self) -> io::Result<()> {
        if self.stamp != Some(stamp(self.path.metadata()?)) {
            *self = Self::load(self.path.clone())?;
        }
        Ok(())
    }
    pub(super) fn begin_update(&mut self) -> Result<Writer, String> {
        let lock = Writer::claim(self.path.with_added_extension("lock"), "session")
            .map_err(|e| e.to_string())?;
        self.refresh().map_err(|e| e.to_string())?;
        Ok(lock)
    }
    pub(super) fn published(&self) -> bool {
        self.stamp.is_some()
    }
    pub(super) fn save(&mut self) -> io::Result<()> {
        // Force a fresh disk read on the next access if publication fails.
        let previous = self.stamp.take();
        let parent = self.path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        let mut writer = std::io::BufWriter::new(temp.as_file_mut());
        self.stored.write_session(parent, &mut writer)?;
        std::io::Write::flush(&mut writer)?;
        drop(writer);
        temp.as_file().sync_all()?;
        let file = if let Some(previous) = previous {
            if stamp(self.path.metadata()?) != previous {
                return Err(io::Error::other("session changed during operation"));
            }
            temp.persist(&self.path)?
        } else {
            temp.persist_noclobber(&self.path)?
        };
        self.stamp = Some(stamp(file.metadata()?));
        File::open(parent)?.sync_all()
    }
}

// Earlier shared checkpoints stored phase and usage but omitted the empty
// history. Only that on-disk header may omit it, never a live session.
pub(super) fn checkpoint_state<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<AgentState<Value>>, D::Error> {
    let Some(mut raw) = Option::<Value>::deserialize(de)? else {
        return Ok(None);
    };
    if let Some(object) = raw.as_object_mut() {
        object.entry("history").or_insert_with(|| json!([]));
    }
    serde_json::from_value(raw)
        .map(Some)
        .map_err(serde::de::Error::custom)
}

impl StoredSession {
    /// A settled turn only appends exchanges. Share its immutable history
    /// and original attachments until an edit, reset or compaction.
    pub(super) fn checkpoint(&self, snapshot: Option<String>, text: &str) -> TurnCheckpoint {
        let mut cp = TurnCheckpoint {
            n: self.next_turn,
            transcript_len: self.transcript.len(),
            snapshot,
            user_text: text.to_owned(),
            ..Default::default()
        };
        if let Some(state) = &self.state {
            cp.history_prefix = Some(state.history().len());
            cp.state = Some(if self.decision.is_some() {
                state.before_group()
            } else {
                state.without_history()
            });
        } else {
            cp.prompt = self.prompt.clone();
            cp.prompt_images = self.prompt_images.clone();
        }
        cp
    }

    pub(super) fn checkpoint_at(&self, index: usize) -> Result<TurnCheckpoint, String> {
        let mut cp = self
            .checkpoints
            .get(index)
            .ok_or("Missing checkpoint.")?
            .clone();
        if let Some(len) = cp.history_prefix.take() {
            let (state, prompt, images) = self.checkpoints[index + 1..]
                .iter()
                .find(|c| c.history_prefix.is_none())
                .map(|c| (&c.state, &c.prompt, &c.prompt_images))
                .unwrap_or((&self.state, &self.prompt, &self.prompt_images));
            let source = state.as_ref().ok_or("Checkpoint history is incomplete.")?;
            let dest = cp.state.as_mut().ok_or("Invalid checkpoint state.")?;
            if !dest.restore_prefix(source, len) {
                return Err("Checkpoint history is incomplete.".into());
            }
            cp.prompt.clone_from(prompt);
            cp.prompt_images.clone_from(images);
        }
        Ok(cp)
    }

    pub(super) fn pin_history(&mut self) -> Result<(), String> {
        if self
            .checkpoints
            .last()
            .is_some_and(|c| c.history_prefix.is_some())
        {
            let index = self.checkpoints.len() - 1;
            self.checkpoints[index] = self.checkpoint_at(index)?;
        }
        Ok(())
    }

    pub(super) fn push_checkpoint(&mut self, cp: TurnCheckpoint) {
        self.next_turn = cp.n + 1;
        self.suggestion = (self.next_question
            && cp
                .evidence
                .as_ref()
                .is_some_and(|e| e.response == "completed"))
        .then(|| suggestions::Suggestion::new(&self.meta.id, cp.n));
        self.checkpoints.push(cp);
        let excess = self.checkpoints.len().saturating_sub(100);
        self.checkpoints.drain(..excess);
    }
}

impl GeneralHost {
    /// Persist the session file and update the shared metadata index together.
    pub(super) fn save_session(&self, guard: &mut SessionSlot) -> Result<(), String> {
        guard.save().map_err(|error| error.to_string())?;
        self.inner
            .store
            .upsert(&guard.stored.meta)
            .map_err(|error| error.to_string())
    }

    pub async fn fork_session(&self, id: &str) -> Result<GeneralSessionView, String> {
        self.copy_session(id, None).await
    }

    /// Branch through the end of message n without changing the source or its files.
    pub async fn branch_at(&self, id: &str, n: u64) -> Result<GeneralSessionView, String> {
        self.copy_session(id, Some(n)).await
    }

    async fn copy_session(
        &self,
        id: &str,
        through: Option<u64>,
    ) -> Result<GeneralSessionView, String> {
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        guard.ensure_settled()?;
        if self.is_busy(id) {
            return Err("Wait until the model is done before branching.".into());
        }
        let source = &guard.stored;
        let now = now_ms();
        let new_id = format!("{:x}-{:x}", now, NEXT_ID.fetch_add(1, Ordering::Relaxed));
        // Copy context, never the parent's charges. Stats sum all session
        // owners, so inherited counters would bill earlier requests twice.
        let mut meta = SessionMeta {
            id: new_id.clone(),
            created_at: now,
            updated_at: now,
            model_calls: 0,
            input_tokens: 0,
            cached_tokens: 0,
            output_tokens: 0,
            cost_known: false,
            cost_usd: 0.0,
            ..source.meta.clone()
        };
        let end = if let Some(n) = through {
            if !meta.title.ends_with("(branch)") {
                meta.title.push_str(" (branch)");
            }
            meta.pinned = false;
            meta.archived = false;
            source
                .checkpoints
                .iter()
                .position(|cp| cp.n == n)
                .ok_or("There is no such reply to branch from.")?
                + 1
        } else {
            meta.title.push_str(" (fork)");
            0
        };
        let settings = self.settings();
        let mut stored = StoredSession {
            meta: meta.clone(),
            config: source.config.clone(),
            confirm_all: source.confirm_all,
            progress_updates: Some(settings.progress_updates),
            next_question: settings.next_question,
            checkpoints: source.checkpoints[..end].to_vec(),
            ..Default::default()
        };
        if through.is_some() && end < source.checkpoints.len() {
            let next = source.checkpoint_at(end)?;
            stored.prompt = next.prompt;
            stored.state = next.state;
            stored.prompt_images = next.prompt_images;
            stored.next_turn = next.n;
            stored.transcript = source
                .transcript
                .get(..next.transcript_len)
                .ok_or("Checkpoint transcript is incomplete.")?
                .to_vec();
        } else {
            stored.prompt = source.prompt.clone();
            stored.state = source.state.clone();
            stored.transcript = source.transcript.clone();
            stored.prompt_images = source.prompt_images.clone();
            stored.last_input = source.last_input;
            stored.last_cached = source.last_cached;
            if through.is_some() {
                stored.next_turn = source.next_turn;
            }
        }
        let path = self.session_path(&new_id).map_err(|e| e.to_string())?;
        let ownership = self.ownership_lock()?;
        if !Path::new(&meta.cwd).is_dir() {
            return Err("workspace no longer exists".into());
        }
        SessionSlot::create(stored, path).map_err(|e| e.to_string())?;
        self.inner.store.upsert(&meta).map_err(|e| e.to_string())?;
        drop(ownership);
        drop(_writer);
        drop(guard);
        self.session(&new_id).await
    }
}

impl GeneralHost {
    pub(crate) fn session_path(&self, id: &str) -> io::Result<PathBuf> {
        if id.is_empty()
            || !id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
        {
            return Err(invalid("invalid session id"));
        }
        Ok(self
            .inner
            .general_dir
            .join("sessions")
            .join(id)
            .join("session.json"))
    }

    pub(super) async fn slot(&self, id: &str) -> Result<Arc<AsyncMutex<SessionSlot>>, String> {
        let cached = self.inner.sessions.lock().await.get(id).cloned();
        if let Some(slot) = cached {
            if let Ok(mut guard) = slot.try_lock() {
                guard.refresh().map_err(|e| e.to_string())?;
            }
            return Ok(slot);
        }
        let path = self.session_path(id).map_err(|e| e.to_string())?;
        let slot = Arc::new(AsyncMutex::new(
            SessionSlot::load(path).map_err(|e| e.to_string())?,
        ));
        let mut sessions = self.inner.sessions.lock().await;
        Ok(sessions.entry(id.to_owned()).or_insert(slot).clone())
    }

    fn queue_path(&self, id: &str) -> Option<PathBuf> {
        let valid = !id.is_empty()
            && id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
        valid.then(|| {
            self.inner
                .general_dir
                .join("sessions")
                .join(id)
                .join("queues.json")
        })
    }

    fn read_queues(&self, id: &str) -> QueuesFile {
        let Some(path) = self.queue_path(id) else {
            return QueuesFile::default();
        };
        let lock = queue_lock(&path);
        let _guard = lock.lock().ok();
        read_queues_file(&path)
    }

    fn update_queues<R>(&self, id: &str, edit: impl FnOnce(&mut QueuesFile) -> R) -> Option<R> {
        let path = self.queue_path(id)?;
        let lock = queue_lock(&path);
        let _guard = lock.lock().ok()?;
        Store::<QueuesFile>::open(&path)
            .ok()?
            .update(|queues| Ok(edit(queues)))
            .ok()
    }

    /// Queue a user message for delivery at the kernel model's next decision step.
    pub fn enqueue_message(&self, id: &str, text: &str) -> bool {
        let text = text.trim();
        if text.is_empty() {
            return false;
        }
        self.update_queues(id, |queues| queues.steer.push(text.to_owned()))
            .is_some()
    }

    /// Queue a whole follow-up turn for after the running turn finishes.
    pub fn enqueue_pending(&self, id: &str, text: &str) -> bool {
        let text = text.trim();
        if text.is_empty() {
            return false;
        }
        self.update_queues(id, |queues| queues.pending.push(text.to_owned()))
            .is_some()
    }

    pub fn take_pending(&self, id: &str) -> Option<String> {
        let path = self.queue_path(id)?;
        let lock = queue_lock(&path);
        let _guard = lock.lock().ok()?;
        if read_queues_file(&path).pending.is_empty() {
            return None;
        }
        Store::<QueuesFile>::open(&path)
            .ok()?
            .update(|queues| Ok((!queues.pending.is_empty()).then(|| queues.pending.remove(0))))
            .ok()?
    }

    pub fn take_queued(&self, id: &str) -> Vec<String> {
        let Some(path) = self.queue_path(id) else {
            return Vec::new();
        };
        let lock = queue_lock(&path);
        let Ok(_guard) = lock.lock() else {
            return Vec::new();
        };
        if read_queues_file(&path).steer.is_empty() {
            return Vec::new();
        }
        Store::<QueuesFile>::open(&path)
            .and_then(|store| store.update(|queues| Ok(std::mem::take(&mut queues.steer))))
            .unwrap_or_default()
    }

    pub fn queued_messages(&self, id: &str) -> Vec<String> {
        let queues = self.read_queues(id);
        queues.steer.into_iter().chain(queues.pending).collect()
    }

    pub fn steering_messages(&self, id: &str) -> Vec<String> {
        self.read_queues(id).steer
    }

    /// An in-flight edit must never fall through to the next unrelated turn.
    pub fn enqueue_while_busy(&self, id: &str, text: &str, next_turn: bool) -> bool {
        let Ok(busy) = self.inner.busy.lock() else {
            return false;
        };
        busy.contains_key(id)
            && if next_turn {
                self.enqueue_pending(id, text)
            } else {
                self.enqueue_message(id, text)
            }
    }

    pub fn pending_messages(&self, id: &str) -> Vec<String> {
        self.read_queues(id).pending
    }

    pub fn is_busy(&self, id: &str) -> bool {
        self.inner
            .busy
            .lock()
            .map(|busy| busy.contains_key(id))
            .unwrap_or(false)
    }

    pub fn any_busy(&self) -> bool {
        self.inner
            .busy
            .lock()
            .map(|busy| !busy.is_empty())
            .unwrap_or(false)
    }

    /// Remove a queued message by exact text, or the newest queued message
    /// when *text* is empty, from either queue (steer or pending turn).
    pub fn unqueue(&self, id: &str, text: &str) -> bool {
        self.unqueue_message(id, text, true) || self.unqueue_message(id, text, false)
    }

    pub fn unqueue_message(&self, id: &str, text: &str, next_turn: bool) -> bool {
        let text = text.trim();
        let Some(path) = self.queue_path(id) else {
            return false;
        };
        let lock = queue_lock(&path);
        let Ok(_guard) = lock.lock() else {
            return false;
        };
        let current = read_queues_file(&path);
        let target = if next_turn {
            &current.pending
        } else {
            &current.steer
        };
        if !can_remove(target, text) {
            return false;
        }
        Store::<QueuesFile>::open(&path)
            .and_then(|store| {
                store.update(|queues| {
                    let target = if next_turn {
                        &mut queues.pending
                    } else {
                        &mut queues.steer
                    };
                    Ok(remove_queued(target, text))
                })
            })
            .unwrap_or(false)
    }

    /// Ask a running turn of *id* to stop. Returns true if a turn was busy.
    pub fn interrupt(&self, id: &str) -> bool {
        let Ok(busy) = self.inner.busy.lock() else {
            return false;
        };
        let Some(interrupt) = busy.get(id) else {
            return false;
        };
        interrupt.fire();
        true
    }

    pub async fn set_flag(
        &self,
        id: &str,
        name: &str,
        on: bool,
    ) -> Result<GeneralSessionView, String> {
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        match name {
            "pinned" => guard.stored.meta.pinned = on,
            "archived" => guard.stored.meta.archived = on,
            _ => return Err("a session can be pinned or archived".to_owned()),
        }
        guard.stored.meta.updated_at = now_ms();
        self.save_session(&mut guard)?;
        Ok(guard.stored.view())
    }

    /// Apply the preference to this session and the default for new sessions.
    pub async fn set_progress_updates(&self, id: &str, enabled: bool) -> Result<(), String> {
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        let previous = guard.stored.progress_updates;
        guard.stored.progress_updates = Some(enabled);
        if let Err(error) = guard.save() {
            guard.stored.progress_updates = previous;
            return Err(error.to_string());
        }
        if let Err(error) = self.save_setting("progress_updates", Some(&Value::Bool(enabled))) {
            guard.stored.progress_updates = previous;
            guard.save().map_err(|rollback| {
                format!("{error}. Could not restore the session setting: {rollback}")
            })?;
            return Err(error);
        }
        Ok(())
    }

    /// Session details beyond the transcript: queue, busy flag and the
    /// checkpoint list the web UI uses for per-message rewind/branch.
    pub async fn session_extras(&self, id: &str) -> Result<Value, String> {
        let slot = self.slot(id).await?;
        let guard = slot.lock().await;
        Ok(self.session_details(&guard.stored, self.is_busy(id)))
    }

    /// Read the last published conversation without waiting for an active turn's
    /// writer. The web stream supplies unpublished text and tool output.
    pub(crate) async fn session_snapshot(
        &self,
        id: &str,
    ) -> Result<(GeneralSessionView, GeneralConfig, Value), String> {
        self.read_session_slot(id, |slot, may_recover| {
            self.read_session_snapshot(slot, self.is_busy(id), may_recover)
        })
        .await
    }

    pub(crate) async fn next_turn_number(&self, id: &str) -> Result<u64, String> {
        self.read_session_slot(id, |slot, _| Ok(slot.stored.next_turn))
            .await
    }

    pub(super) async fn read_session_slot<T>(
        &self,
        id: &str,
        read: impl FnOnce(&SessionSlot, bool) -> Result<T, String>,
    ) -> Result<T, String> {
        let slot = self.slot(id).await?;
        match slot.try_lock() {
            Ok(guard) => read(&guard, true),
            Err(_) => {
                let committed =
                    SessionSlot::load(self.session_path(id).map_err(|e| e.to_string())?)
                        .map_err(|e| e.to_string())?;
                read(&committed, false)
            }
        }
    }

    fn read_session_snapshot(
        &self,
        slot: &SessionSlot,
        busy: bool,
        may_recover: bool,
    ) -> Result<(GeneralSessionView, GeneralConfig, Value), String> {
        let mut view = slot.stored.view();
        if !busy && may_recover {
            view.transcript.extend(slot.interrupted()?);
        }
        let config = slot.stored.config.clone().unwrap_or_else(|| self.config());
        let extras = self.session_details(&slot.stored, busy);
        Ok((view, config, extras))
    }

    fn session_details(&self, stored: &StoredSession, busy: bool) -> Value {
        let id = &stored.meta.id;
        let checkpoints: Vec<Value> = stored
            .checkpoints
            .iter()
            .map(|checkpoint| {
                json!({
                    "n": checkpoint.n,
                    "transcript_index": checkpoint.transcript_len,
                    "has_snapshot": checkpoint.snapshot.is_some(),
                    "has_after": checkpoint.after.is_some(),
                    "input_tokens": checkpoint.input_tokens,
                    "output_tokens": checkpoint.output_tokens,
                })
            })
            .collect();
        json!({
            "queued": self.queued_messages(id),
            "pending": self.pending_messages(id),
            "busy": busy,
            "active_turn_id": self.active_turn_id(id),
            "checkpoints": checkpoints,
            "next_turn": stored.next_turn,
            "decision": stored.decision,
            "confirm_all": stored.confirm_all,
            "unattended": stored.unattended,
            "max_cost_usd": stored.max_cost_usd,
            "progress_updates": stored.progress_updates(),
            "next_question": stored.next_question,
            "suggestion_turn": stored.suggestion.as_ref().map(|s| &s.turn),
            "undo_available": stored.undo_after.is_some(),
            "last_input_tokens": stored.last_input,
            "last_cached_tokens": stored.last_cached,
        })
    }

    pub async fn rename_session(
        &self,
        id: &str,
        title: &str,
    ) -> Result<GeneralSessionView, String> {
        let title = title.trim();
        if title.is_empty() {
            return Err("title cannot be empty".to_owned());
        }
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        guard.stored.meta.title = title.to_owned();
        guard.stored.meta.updated_at = now_ms();
        self.save_session(&mut guard)?;
        Ok(guard.stored.view())
    }

    pub async fn list_sessions(&self) -> Result<Vec<SessionMeta>, String> {
        self.inner.store.list().map_err(|error| error.to_string())
    }

    pub async fn latest_session_for(&self, cwd: &Path) -> Result<Option<SessionMeta>, String> {
        let cwd = cwd
            .canonicalize()
            .map_err(|error| error.to_string())?
            .to_string_lossy()
            .into_owned();
        let sessions = self.list_sessions().await?;
        Ok(sessions
            .into_iter()
            .filter(|meta| meta.cwd == cwd)
            .max_by_key(|meta| meta.updated_at))
    }

    pub async fn session(&self, id: &str) -> Result<GeneralSessionView, String> {
        let slot = self.slot(id).await?;
        let guard = slot.lock().await;
        let mut view = guard.stored.view();
        view.transcript.extend(guard.interrupted()?);
        Ok(view)
    }

    pub async fn delete_session(&self, id: &str) -> Result<(), String> {
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        let mut sessions = self.inner.sessions.lock().await;
        let _lock = self.ownership_lock()?;
        self.check_active_work(id)?;
        let dir = guard.path.parent().ok_or("invalid session directory")?;
        let trash = self.inner.general_dir.join("trash");
        std::fs::create_dir_all(&trash).map_err(|e| e.to_string())?;
        let target = trash.join(id);
        if target.try_exists().map_err(|e| e.to_string())? {
            return Err("A trash entry with this ID already exists.".into());
        }
        std::fs::rename(dir, &target).map_err(|e| e.to_string())?;
        if let Err(error) = self.inner.store.remove(id) {
            std::fs::rename(target, dir).map_err(|e| format!("{error}; restore failed: {e}"))?;
            return Err(error.to_string());
        }
        sessions.remove(id);
        Ok(())
    }

    pub fn trash_list(&self) -> Vec<Value> {
        let trash = self.inner.general_dir.join("trash");
        let Ok(entries) = std::fs::read_dir(&trash) else {
            return Vec::new();
        };
        let mut items = Vec::new();
        for entry in entries.flatten() {
            let id = entry.file_name().to_string_lossy().into_owned();
            let meta_path = entry.path().join("session.json");
            let meta: Option<SessionMeta> = std::fs::read_to_string(&meta_path)
                .ok()
                .and_then(|text| serde_json::from_str::<StoredSession>(&text).ok())
                .map(|stored| stored.meta);
            items.push(json!({
                "id": id,
                "title": meta.as_ref().map(|meta| meta.title.clone()).unwrap_or_default(),
                "cwd": meta.as_ref().map(|meta| meta.cwd.clone()).unwrap_or_default(),
                "deleted_at": std::fs::metadata(entry.path())
                    .and_then(|meta| meta.modified())
                    .ok()
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map(|duration| duration.as_millis() as u64)
                    .unwrap_or(0),
            }));
        }
        items.sort_by_key(|item| std::cmp::Reverse(item["deleted_at"].as_u64().unwrap_or(0)));
        items
    }

    pub async fn restore_session(&self, id: &str) -> Result<GeneralSessionView, String> {
        if id.is_empty()
            || !id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
        {
            return Err("invalid session id".to_owned());
        }
        let mut sessions = self.inner.sessions.lock().await;
        let _lock = self.ownership_lock()?;
        let source = self.inner.general_dir.join("trash").join(id);
        let path = self.session_path(id).map_err(|error| error.to_string())?;
        let dir = path.parent().ok_or("invalid session path")?;
        let stored = SessionSlot::load(source.join("session.json"))
            .map_err(|error| format!("invalid trashed session: {error}"))?
            .stored;
        if dir.try_exists().map_err(|e| e.to_string())? {
            return Err("An active session with this ID already exists.".into());
        }
        std::fs::create_dir_all(self.inner.general_dir.join("sessions"))
            .map_err(|error| error.to_string())?;
        std::fs::rename(&source, dir).map_err(|error| error.to_string())?;
        if let Err(error) = self.inner.store.upsert(&stored.meta) {
            std::fs::rename(dir, &source).map_err(|e| format!("{error}, rollback failed: {e}"))?;
            return Err(error.to_string());
        }
        sessions.remove(id);
        Ok(stored.view())
    }

    /// Remove only an entry in the trash. Live sessions use a separate path.
    pub(crate) fn purge_trashed_session(&self, id: &str) -> Result<(), String> {
        self.session_path(id).map_err(|error| error.to_string())?;
        let _lock = self.ownership_lock()?;
        let trash = self.inner.general_dir.join("trash");
        let folder = trash.join(id);
        for path in [&trash, &folder] {
            let meta = path.symlink_metadata().map_err(|error| error.to_string())?;
            if !meta.is_dir() {
                return Err("Invalid trash directory.".into());
            }
        }
        std::fs::remove_dir_all(folder).map_err(|error| error.to_string())
    }

    pub fn empty_trash(&self) -> Result<usize, String> {
        let _lock = self.ownership_lock()?;
        let trash = self.inner.general_dir.join("trash");
        let entries = match std::fs::read_dir(&trash) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e.to_string()),
        };
        let mut folders = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                SessionSlot::load(entry.path().join("session.json")).map_err(|e| e.to_string())?;
                folders.push(entry.path());
            }
        }
        for folder in &folders {
            std::fs::remove_dir_all(folder).map_err(|e| e.to_string())?;
        }
        Ok(folders.len())
    }

    /// Session search across title, workspace, model and user-visible text
    /// (user messages and assistant replies). Tool output, reasoning, command
    /// arguments and persisted state are never searched.
    pub async fn search_sessions_hits(
        &self,
        query: &str,
    ) -> Result<Vec<(SessionMeta, String)>, String> {
        let needle = query.trim().to_lowercase();
        let sessions = self.list_sessions().await?;
        if needle.is_empty() {
            return Ok(sessions
                .into_iter()
                .take(30)
                .map(|meta| (meta, String::new()))
                .collect());
        }
        let mut hits = Vec::new();
        for meta in sessions {
            let haystack =
                format!("{} {} {} {}", meta.id, meta.title, meta.cwd, meta.model).to_lowercase();
            let mut line = String::new();
            let matched = if haystack.contains(&needle) {
                true
            } else if let Ok(path) = self.session_path(&meta.id) {
                SessionSlot::load(path)
                    .ok()
                    .map(|slot| visible_match_line(&slot.stored, &needle))
                    .unwrap_or_default()
                    .map(|found| line = found)
                    .is_some()
            } else {
                false
            };
            if matched {
                hits.push((meta, line));
                if hits.len() >= 60 {
                    break;
                }
            }
        }
        Ok(hits)
    }

    pub async fn search_sessions(&self, query: &str) -> Result<Vec<SessionMeta>, String> {
        Ok(self
            .search_sessions_hits(query)
            .await?
            .into_iter()
            .map(|(meta, _)| meta)
            .collect())
    }

    /// Delete a session for good (skip the trash): used by `sessions rm`.
    pub async fn purge_session(&self, id: &str) -> Result<(), String> {
        let slot = self.slot(id).await?;
        let mut guard = slot.try_lock().map_err(|_| "Session is busy.")?;
        let _writer = guard.begin_update()?;
        let mut sessions = self.inner.sessions.lock().await;
        let _lock = self.ownership_lock()?;
        self.check_active_work(id)?;
        let dir = guard.path.parent().ok_or("invalid session directory")?;
        self.inner.store.remove(id).map_err(|e| e.to_string())?;
        if let Err(error) = std::fs::remove_dir_all(dir) {
            self.inner
                .store
                .upsert(&guard.stored.meta)
                .map_err(|e| e.to_string())?;
            return Err(error.to_string());
        }
        sessions.remove(id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(turns: usize, full: bool) -> StoredSession {
        let mut session = StoredSession {
            prompt: "original".into(),
            prompt_images: vec!["attachment".into()],
            state: Some(
                serde_json::from_value(json!({"history":[],"phase":"Ready","usage":[]})).unwrap(),
            ),
            ..Default::default()
        };
        for i in 0..turns {
            let mut cp = session.checkpoint(None, "next");
            if full {
                cp.history_prefix = None;
                cp.state = session.state.clone();
                cp.prompt = session.prompt.clone();
                cp.prompt_images = session.prompt_images.clone();
            }
            session.push_checkpoint(cp);
            let text = format!("{i}-{}", "x".repeat(1024));
            assert!(
                session
                    .state
                    .as_mut()
                    .unwrap()
                    .append_input(json!({"role":"user","content":text}))
            );
            session.transcript.push(TranscriptEntry::Assistant { text });
        }
        session
    }

    #[test]
    fn history_is_shared_until_edit_and_survives_legacy_reload_and_eviction() {
        let old = sample(10, true);
        let mut stored = sample(10, false);
        let encoded = serde_json::to_vec(&stored).unwrap();
        assert!(encoded.len() * 2 < serde_json::to_vec(&old).unwrap().len());
        let mut legacy = json!(stored);
        for cp in legacy["checkpoints"].as_array_mut().unwrap() {
            cp["state"].as_object_mut().unwrap().remove("history");
        }
        let legacy: StoredSession = serde_json::from_value(legacy).unwrap();
        let loaded: StoredSession =
            serde_json::from_slice(&serde_json::to_vec(&old).unwrap()).unwrap();
        for index in 0..10 {
            let a = stored.checkpoint_at(index).unwrap();
            let b = loaded.checkpoint_at(index).unwrap();
            assert_eq!(json!(a.state), json!(b.state));
            assert_eq!(
                json!(legacy.checkpoint_at(index).unwrap().state),
                json!(b.state)
            );
            assert_eq!(a.prompt_images, b.prompt_images);
            assert_eq!(a.prompt, b.prompt);
        }
        stored.pin_history().unwrap();
        stored.state = None;
        stored.prompt_images.clear();
        let restored = stored.checkpoint_at(7).unwrap();
        assert_eq!(json!(restored.state), json!(old.checkpoints[7].state));
        assert_eq!(restored.prompt_images, old.prompt_images);
        let mut long = sample(500, false);
        assert_eq!(long.checkpoints.len(), 100);
        assert_eq!(
            long.checkpoint_at(0)
                .unwrap()
                .state
                .unwrap()
                .history()
                .len(),
            400
        );
        long.state = None;
        assert!(long.checkpoint_at(0).is_err());
    }

    /// Run in an isolated process to include allocator RSS and a durable save.
    #[test]
    #[ignore = "paired storage measurement, use release mode"]
    fn history_storage_measurement() {
        let turns: usize = std::env::var("JEEVES_BENCH_TURNS")
            .unwrap_or_else(|_| "100".into())
            .parse()
            .unwrap();
        assert!([10, 50, 100, 500].contains(&turns));
        let full = std::env::var_os("JEEVES_BENCH_FULL").is_some();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample/session.json");
        let mut stored = sample(turns, full);
        stored.meta.id = "sample".into();
        let start = std::time::Instant::now();
        SessionSlot::create(stored, path.clone()).unwrap();
        let micros = start.elapsed().as_micros();
        let bytes = path.metadata().unwrap().len();
        let stored = SessionSlot::load(path).unwrap().stored;
        assert_eq!(
            stored
                .checkpoint_at(stored.checkpoints.len() - 1)
                .unwrap()
                .state
                .unwrap()
                .history()
                .len(),
            turns - 1
        );
        println!("history turns={turns} full={full} bytes={bytes} save_us={micros}");
    }

    #[tokio::test]
    async fn session_search_matches_only_user_visible_text_and_returns_snippet() {
        let tmp = tempfile::tempdir().unwrap();
        let host = GeneralHost::open(tmp.path().join("home")).unwrap();
        let cwd = tmp.path().join("work");
        std::fs::create_dir(&cwd).unwrap();
        let created = host
            .create_session(&cwd, Some("Search fixture"))
            .await
            .unwrap();
        let mut stored = StoredSession {
            meta: created.meta.clone(),
            transcript: vec![
                TranscriptEntry::User {
                    text: "please inspect the visible marker".into(),
                },
                TranscriptEntry::Assistant {
                    text: "I found visible-marker in the reply".into(),
                },
                TranscriptEntry::Tool {
                    id: "tool-1".into(),
                    command: "echo hidden-tool-only".into(),
                    status: "exit 0".into(),
                    output: "output-hidden-tool-only-marker".into(),
                },
                TranscriptEntry::Error {
                    message: "error-hidden-marker".into(),
                },
            ],
            ..Default::default()
        };
        stored.meta.id = created.meta.id.clone();
        let path = host.session_path(&created.meta.id).unwrap();
        std::fs::write(&path, serde_json::to_vec(&stored).unwrap()).unwrap();
        let hits = host.search_sessions_hits("visible-marker").await.unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].1.contains("visible-marker"), "{:?}", hits[0].1);
        assert!(
            host.search_sessions("hidden-tool-only")
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            host.search_sessions("output-hidden")
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            host.search_sessions("error-hidden")
                .await
                .unwrap()
                .is_empty()
        );
    }
}
