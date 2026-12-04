//! The background memory worker: distillation, mirroring, and nothing on the turn's clock.
//!
//! The reply is persisted before this work starts. A worker wakes on a nudge (or a heartbeat),
//! checks whether consolidation is due, mirrors facts into pages and announces new facts on the
//! next turn. Failed work leaves its source batch recoverable; it never blocks the turn.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicI32, Ordering},
};
use std::time::Duration;

use jeeves_config::Settings;
use jeeves_model::Resolved;
use jeeves_state::{Chat, Episodes, Facts};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

const HEARTBEAT: Duration = Duration::from_mins(1);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// Model-request registration belongs to the host. The memory crate asks the host to wrap a
/// resolved model before a background call; it never learns about SQLite or running turns.
pub trait MemoryMeter: Send + Sync {
    fn metered(&self, resolved: &Resolved, purpose: &str, turn_id: &str) -> Resolved;
    fn new_turn_id(&self) -> String;
}

pub struct Deps {
    pub chat: Chat,
    pub facts: Facts,
    pub episodes: Episodes,
    pub settings: Arc<std::sync::RwLock<Settings>>,
    pub resolved: Arc<std::sync::RwLock<Option<Resolved>>>,
    pub meter: Arc<dyn MemoryMeter>,
    /// Opaque host-owned lock guard: keeps the Runtime's execution ownership alive while the
    /// worker runs, without making this crate depend on the host lock type.
    pub owner: Option<Arc<dyn Send + Sync>>,
}

pub struct MemoryWorker {
    stop: Arc<AtomicBool>,
    wake: Arc<Notify>,
    pending: Arc<AtomicI32>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl MemoryWorker {
    pub fn spawn(deps: Deps) -> Arc<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let wake = Arc::new(Notify::new());
        let pending = Arc::new(AtomicI32::new(0));

        let worker = Arc::new(Self {
            handle: Mutex::new(None),
            stop: stop.clone(),
            wake: wake.clone(),
            pending: pending.clone(),
        });

        let handle = tokio::spawn(async move {
            let mut last_tick = LastTick::default();
            loop {
                tokio::select! {
                    _ = wake.notified() => {}
                    _ = tokio::time::sleep(HEARTBEAT) => {}
                }
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                if let Err(error) = run_once(&deps, &pending, &mut last_tick).await {
                    eprintln!(
                        "(jeeves) memory work failed; persistent state retained for retry or restart: {error:#}"
                    );
                }
            }
        });
        *worker
            .handle
            .lock()
            .expect("the worker-handle lock should not be poisoned") = Some(handle);
        worker
    }

    pub fn wake(&self) {
        self.wake.notify_one();
    }

    pub fn take_pending(&self) -> i32 {
        self.pending.swap(0, Ordering::SeqCst)
    }

    pub async fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.wake.notify_one();
        let handle = self
            .handle
            .lock()
            .expect("the worker-handle lock should not be poisoned")
            .take();
        if let Some(mut handle) = handle
            && tokio::time::timeout(SHUTDOWN_GRACE, &mut handle)
                .await
                .is_err()
        {
            handle.abort();
            let _ = handle.await;
            eprintln!(
                "(jeeves) stalled memory extraction cancelled and joined; its unfinished source batch remains recoverable"
            );
        }
    }
}

impl Drop for MemoryWorker {
    fn drop(&mut self) {
        if let Some(handle) = self
            .handle
            .get_mut()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            handle.abort();
        }
    }
}

async fn run_once(deps: &Deps, pending: &AtomicI32, last: &mut LastTick) -> anyhow::Result<()> {
    let turn_id = deps.meter.new_turn_id();
    let resolved = {
        let guard = deps
            .resolved
            .read()
            .expect("the resolved lock should not be poisoned");
        guard
            .as_ref()
            .map(|model| deps.meter.metered(model, "workspace-memory", &turn_id))
    };
    let settings = {
        let guard = deps
            .settings
            .read()
            .expect("the settings lock should not be poisoned");
        guard.clone()
    };

    let new_facts = if let Some(resolved) = &resolved
        && settings.learns_automatically()
    {
        crate::consolidation::consolidate_if_due(
            &deps.chat,
            &deps.facts,
            &deps.episodes,
            resolved.client.as_ref(),
            &resolved.small_model,
            settings.consolidate_every,
        )
        .await?
    } else {
        0
    };
    if new_facts > 0 {
        pending.fetch_add(new_facts as i32, Ordering::SeqCst);
        eprintln!(
            "(jeeves) memory consolidation: {new_facts} new facts (the next turn will mention them)"
        );
    }

    let bundle = crate::bundle::Bundle::for_layer(&settings.home, settings.tenant_memory());

    if let (Some(resolved), true) = (&resolved, new_facts > 0)
        && let Err(error) = crate::tidy::after_consolidation(
            &deps.facts,
            &bundle,
            resolved.client.as_ref(),
            &resolved.small_model,
            new_facts,
        )
        .await
    {
        eprintln!("(jeeves) memory tidy failed (facts and pages are intact): {error:#}");
    }
    let pages = page_fingerprint(&bundle).await?;
    let projection = projection_digest(deps).await?;
    if last.pages.as_ref() == Some(&pages) && last.projection.as_ref() == Some(&projection) {
        return Ok(());
    }
    match crate::mirror::reindex_from_pages(&deps.facts, &bundle).await {
        Ok(0) => {}
        Ok(restored) => {
            eprintln!("(jeeves) memory library: restored {restored} facts from their pages")
        }
        Err(error) => {
            eprintln!("(jeeves) memory reindex from pages failed (nothing was changed): {error}")
        }
    }
    match crate::mirror::sync_edited_pages(&deps.facts, &bundle).await {
        Ok(sync) if sync.changed() => eprintln!(
            "(jeeves) memory library: took your page edits ({} changed, {} removed, {} added)",
            sync.updated, sync.deleted, sync.added
        ),
        Ok(_) => {}
        Err(error) => {
            eprintln!("(jeeves) memory page sync failed (pages and facts are both intact): {error}")
        }
    }

    let projection = projection_digest(deps).await?;
    if last.projection.as_deref() == Some(projection.as_str()) {
        last.pages = Some(page_fingerprint(&bundle).await?);
        return Ok(());
    }
    let mut projection_ok = true;

    match crate::mirror::mirror_facts(&deps.facts, &bundle).await {
        Ok(report) if report.written > 0 || report.skipped > 0 => eprintln!(
            "(jeeves) memory library: wrote {} pages{}",
            report.written,
            if report.skipped > 0 {
                format!(
                    ", {} pages were edited by hand and left alone",
                    report.skipped
                )
            } else {
                String::new()
            }
        ),
        Ok(_) => {}
        Err(error) => {
            projection_ok = false;
            eprintln!(
                "(jeeves) memory-library mirror failed (the facts themselves are fine): {error}"
            )
        }
    }
    if projection_ok {
        last.projection = Some(projection);
        last.pages = Some(page_fingerprint(&bundle).await?);
    }
    Ok(())
}

/// What the previous heartbeat left behind. When neither the page files nor the facts changed
/// since then, restoring from pages, syncing hand edits and mirroring are all no-ops, so an idle
/// tick stops after two cheap reads instead of parsing every page against the database.
#[derive(Default)]
pub(crate) struct LastTick {
    pages: Option<String>,
    projection: Option<String>,
}

/// Name, size and modification time of every file in the memory directory, off the async
/// threads. Any hand edit, added or removed page changes it.
async fn page_fingerprint(bundle: &crate::bundle::Bundle) -> anyhow::Result<String> {
    let root = bundle.root().to_path_buf();
    tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
        let mut entries = Vec::new();
        match std::fs::read_dir(&root) {
            Ok(dir) => {
                for entry in dir {
                    let entry = entry?;
                    let meta = entry.metadata()?;
                    let modified = meta
                        .modified()?
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos();
                    entries.push((
                        entry.file_name().to_string_lossy().into_owned(),
                        meta.len(),
                        modified,
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        entries.sort();
        Ok(jeeves_state::ledger::digest_of(&serde_json::to_vec(
            &entries,
        )?))
    })
    .await?
}

async fn projection_digest(deps: &Deps) -> anyhow::Result<String> {
    let facts = deps.facts.all_by_subject(u32::MAX).await?;
    let episodes = deps.episodes.recent(u32::MAX).await?;
    let facts: Vec<_> = facts
        .iter()
        .map(|row| {
            (
                row.id,
                &row.subject,
                &row.content,
                &row.source,
                &row.kind,
                &row.created_at,
            )
        })
        .collect();
    let episodes: Vec<_> = episodes
        .iter()
        .map(|row| (row.id, &row.happened_at, &row.summary, &row.created_at))
        .collect();
    Ok(jeeves_state::ledger::digest_of(&serde_json::to_vec(&(
        facts, episodes,
    ))?))
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod worker_tests;
