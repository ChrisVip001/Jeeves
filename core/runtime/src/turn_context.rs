use crate::events::EventOutlet;
use jeeves_config::Settings;
use jeeves_loop::Steering;
use jeeves_protocol::{ErrorObject, codes};
use jeeves_state::{Chat, Episodes, Facts};
use std::sync::{Arc, Mutex};
use tokio::sync::Mutex as AsyncMutex;

pub trait TurnStores {
    fn chat(&self) -> &Chat;
    fn facts(&self) -> &Facts;
    fn episodes(&self) -> &Episodes;
    fn settings(&self) -> Settings;
    fn session_write_lock(&self, session_id: &str) -> Arc<AsyncMutex<()>>;
}

/// Positioning info for one turn: session, turn, event outlet, cancellation token, working directory.
/// The same reason as Injections for bundling into a struct: they **always change together**,
/// and clippy stops at the 8th parameter.
#[derive(Clone)]
pub struct TurnFrame<'a> {
    pub session_id: &'a str,
    pub turn_id: &'a str,
    pub sink: &'a dyn EventOutlet,
    pub interaction_tool: Option<&'a jeeves_tools::Tool>,
    pub interrupt: Option<Arc<jeeves_loop::Interrupt>>,
    pub worktree: Option<std::path::PathBuf>,
    pub turn_cwd: Option<std::path::PathBuf>,
    pub local_sources: Option<jeeves_tools::source_scope::LocalSources>,
    pub tool_limits: Arc<jeeves_tools::web::TurnLimits>,
    /// Resume from a checkpoint instead of assembling history (crash recovery).
    pub resume: Option<jeeves_loop::Resume>,
    /// The checkpoint outlet: every tool-results boundary lands here (None = no checkpointing).
    pub checkpoint: Option<jeeves_loop::CheckpointSink>,
    /// Additions accepted while this turn runs (`turn/steer`). Same channel for every round of
    /// the turn, including stop-hook continuations — a message added during round 2 is still
    /// "about this turn".
    pub steering: Option<Arc<Mutex<Steering>>>,
}

/// The working directory the session remembers (migration 0018). `None` = it never chose one, or
/// it chose one that has since disappeared — a vanished directory must not silently become "the
/// process cwd": that would turn a missing workspace into writes landing somewhere unexpected.
pub async fn session_cwd<H: TurnStores>(host: &H, session_id: &str) -> Option<std::path::PathBuf> {
    let row = host.chat().session(session_id).await.ok().flatten()?;
    let cwd = row.cwd?;
    let path = std::path::PathBuf::from(&cwd);
    if !path.is_dir() {
        eprintln!(
            "(jeeves) the working directory {cwd} recorded for session {session_id} is gone; this turn has no writable scope"
        );
        return None;
    }
    Some(path)
}

/// Admission check for this turn's working directory (fail-closed): when given, it must be an existing
/// absolute path — silent fallback turns "I thought I was working in dir A" into the hardest bug to trace.
/// An empty string counts as not given.
pub fn resolve_turn_cwd(cwd: &Option<String>) -> Result<Option<std::path::PathBuf>, ErrorObject> {
    let Some(text) = cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let path = std::path::PathBuf::from(text);
    if !path.is_absolute() {
        return Err(ErrorObject::new(
            codes::INVALID_PARAMS,
            format!("cwd '{text}' must be an absolute path"),
        ));
    }
    if !path.is_dir() {
        return Err(ErrorObject::new(
            codes::INVALID_PARAMS,
            format!("cwd '{text}' does not exist or is not a directory"),
        ));
    }
    Ok(Some(path))
}

/// The longest a pre-loop step (local retrieval or compaction) may take before Jeeves
/// proceeds without it. Cancellation is the real protection — this only keeps a hung
/// provider from holding the turn hostage.
pub const PRELOOP_TIMEOUT: std::time::Duration = std::time::Duration::from_mins(1);

/// Race a pre-loop step against the user's stop.
///
/// Local retrieval and history compaction run before the loop's cancellation check. `None` means
/// the turn was stopped, and the caller proceeds without that step instead of blocking —
/// the loop sees the same cancellation on its first iteration and answers honestly.
pub async fn interruptible<T>(
    interrupt: Option<&Arc<jeeves_loop::Interrupt>>,
    what: &str,
    future: impl std::future::Future<Output = T>,
) -> Option<T> {
    match interrupt {
        Some(cancel) => tokio::select! {
            biased;
            _ = cancel.wait() => {
                eprintln!("(jeeves) interrupted: no longer waiting for {what}");
                None
            }
            value = future => Some(value),
        },
        None => Some(future.await),
    }
}

/// The longest slice of the message used as the search query. FTS5 turns every word into an
/// OR term, so an unbounded paste would build an unbounded `MATCH` expression.
const QUERY_CHARS: usize = 300;

/// Memory lookup for this turn: plain keyword search over the user's own message.
///
/// There is no model call here any more. The old retrieval gate spent a small-model round trip
/// per turn to decide whether to search at all; the search itself is a local FTS5 query
/// (microseconds), so it simply runs every turn and the top hits ride in the prompt tail. When
/// the model needs more, it asks with the memory tools.
pub async fn retrieve_memory<H: TurnStores>(
    host: &H,
    message: &str,
    settings: &Settings,
    frame: &TurnFrame<'_>,
) -> String {
    if frame.resume.is_some() {
        return String::new();
    }
    let query: String = message.chars().take(QUERY_CHARS).collect();
    match interruptible(
        frame.interrupt.as_ref(),
        "memory retrieval",
        tokio::time::timeout(
            PRELOOP_TIMEOUT,
            jeeves_memory::retrieve_context(
                host.facts(),
                host.episodes(),
                &query,
                settings.retrieval_top_k.max(1) as u32,
            ),
        ),
    )
    .await
    {
        Some(Ok(Ok(text))) => text,
        Some(Ok(Err(error))) => {
            eprintln!("(jeeves) memory lookup unavailable: {error}");
            String::new()
        }
        Some(Err(_)) => {
            eprintln!("(jeeves) memory lookup timed out");
            String::new()
        }
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_stop_does_not_wait_for_a_slow_preloop_step() {
        let cancel = jeeves_loop::Interrupt::new();
        let trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            trigger.cancel();
        });

        let started = std::time::Instant::now();
        let result = interruptible(
            Some(&cancel),
            "a long test step",
            tokio::time::sleep(std::time::Duration::from_secs(30)),
        )
        .await;

        assert!(
            result.is_none(),
            "an interrupted step should not return a result"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_millis(500),
            "a stop has to take effect at once, not after the step finishes: {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn without_an_interrupt_the_step_just_runs() {
        let value = interruptible(None, "a test step", async { 7 }).await;
        assert_eq!(
            value,
            Some(7),
            "with no interrupt signal the behaviour is unchanged"
        );
    }
}
