//! Session files are shared by CLI, Desktop, Web and ACP processes. The
//! per-session file lock is held across a turn; other readers see an atomic file.
use super::*;
use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;

pub(super) type Stamp = (u64, u64, i64, i64);
pub(super) fn stamp(metadata: fs::Metadata) -> Stamp {
    (
        metadata.ino(),
        metadata.len(),
        metadata.mtime(),
        metadata.mtime_nsec(),
    )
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
        if let Some(state) = self.state.as_ref().and_then(Value::as_object)
            && let Some(history) = state.get("history").and_then(Value::as_array)
        {
            cp.history_prefix = Some(history.len());
            cp.state = Some(Value::Object(
                state
                    .iter()
                    .filter(|(k, _)| k.as_str() != "history")
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            ));
        } else {
            cp.state = self.state.clone();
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
            let history = state
                .as_ref()
                .and_then(|s| s["history"].as_array())
                .and_then(|h| h.get(..len))
                .ok_or("Checkpoint history is incomplete.")?;
            let dest = cp
                .state
                .as_mut()
                .and_then(Value::as_object_mut)
                .ok_or("Invalid checkpoint state.")?;
            dest.insert("history".into(), Value::Array(history.to_vec()));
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
        self.checkpoints.push(cp);
        let excess = self.checkpoints.len().saturating_sub(100);
        self.checkpoints.drain(..excess);
    }
}

impl GeneralHost {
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
        let mut stored = StoredSession {
            meta: meta.clone(),
            config: source.config.clone(),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(turns: usize, full: bool) -> StoredSession {
        let mut session = StoredSession {
            prompt: "original".into(),
            prompt_images: vec!["attachment".into()],
            state: Some(json!({"history":[],"phase":"Ready","usage":[]})),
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
            session.state.as_mut().unwrap()["history"].as_array_mut().unwrap().push(
                json!({"reply":{"text":text,"calls":[],"state":null,"usage":{}},"observations":[]}));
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
        let loaded: StoredSession =
            serde_json::from_slice(&serde_json::to_vec(&old).unwrap()).unwrap();
        for index in 0..10 {
            let a = stored.checkpoint_at(index).unwrap();
            let b = loaded.checkpoint_at(index).unwrap();
            assert_eq!(a.state, b.state);
            assert_eq!(a.prompt_images, b.prompt_images);
            assert_eq!(a.prompt, b.prompt);
        }
        stored.pin_history().unwrap();
        stored.state = None;
        stored.prompt_images.clear();
        let restored = stored.checkpoint_at(7).unwrap();
        assert_eq!(restored.state, old.checkpoints[7].state);
        assert_eq!(restored.prompt_images, old.prompt_images);
        let mut long = sample(500, false);
        assert_eq!(long.checkpoints.len(), 100);
        assert_eq!(
            long.checkpoint_at(0).unwrap().state.unwrap()["history"]
                .as_array()
                .unwrap()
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
                .unwrap()["history"]
                .as_array()
                .unwrap()
                .len(),
            turns - 1
        );
        println!("history turns={turns} full={full} bytes={bytes} save_us={micros}");
    }
}
