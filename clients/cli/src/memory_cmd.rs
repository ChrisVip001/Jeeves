//! `jeeves memory` — memory maintenance, asked of the running Runtime.
//!
//! `jeeves memory backfill` rebuilds ledger rows from chat history; `jeeves memory rebuild` regenerates
//! the plaintext library from the facts, after folding any hand edits of its pages back in. Both
//! are `memory/*` calls over `<home>/runtime.sock`: the Runtime that owns state.db does the
//! writing, so a rebuild never races its memory worker.

use std::path::Path;

use anyhow::{Result, anyhow};
use jeeves_protocol::{MemoryBackfillResponse, MemoryRebuildResponse, methods};
use serde_json::json;

use crate::runtime_conn::Runtime;

pub async fn run(home: &Path, args: &[String]) -> Result<()> {
    let backfill = match args.first().map(String::as_str) {
        Some("backfill") => true,
        None | Some("rebuild") => false,
        Some(other) => {
            anyhow::bail!("Unknown subcommand '{other}'. Options: rebuild (default), backfill.")
        }
    };
    let runtime = Runtime::connect(home).await?;
    let done = if backfill {
        run_backfill(&runtime).await
    } else {
        rebuild(&runtime).await
    };
    runtime.close().await?;
    done
}

/// Turn what `chat_log` already holds into ledger rows, marked `folded`.
///
/// Only useful once (after migration 0020) and honest about its ceiling: the view it
/// reads was already truncated to 200 characters per tool output, so those turns cannot
/// be rebuilt exactly — the `folded` mark says so on every row.
async fn run_backfill(runtime: &Runtime) -> Result<()> {
    println!(
        "Backfilling the ledger from chat_log (historical tool output survives as summaries only, marked folded)…"
    );
    let report: MemoryBackfillResponse = runtime
        .call(methods::MEMORY_BACKFILL, json!({}))
        .await
        .map_err(|why| anyhow!(why))?;
    if let Some(before) = report.already_filled {
        println!("The ledger already holds {before} turns; not backfilling (it only runs once).");
        return Ok(());
    }
    println!(
        "Backfill done: {} sessions, {} turns, {} rows. Those turns can only be rebuilt down to the folded text — there was never a fuller record.",
        report.sessions, report.turns, report.rows
    );
    Ok(())
}

/// Regenerate the plaintext library from the facts (`<home>/memory/`).
///
/// Not a migration: a maintenance command for the day a page was deleted, a fact was
/// edited behind the file's back, or someone wants to see the library rebuilt from the
/// index. Pages a human edited are left alone (and counted), because the file wins.
async fn rebuild(runtime: &Runtime) -> Result<()> {
    let report: MemoryRebuildResponse = runtime
        .call(methods::MEMORY_REBUILD, json!({}))
        .await
        .map_err(|why| anyhow!(why))?;
    if report.restored > 0 {
        println!(
            "Restored {} facts from their pages (same ids as before)",
            report.restored
        );
    }
    if report.updated + report.deleted + report.added > 0 {
        println!(
            "Took your page edits first: {} facts changed, {} removed, {} added",
            report.updated, report.deleted, report.added
        );
    }
    println!(
        "Memory library: {} pages written, {} pages left alone (edited by hand), {} subjects have no facts left (pages kept)",
        report.written, report.skipped, report.orphaned
    );
    println!("Catalog and change history are in {}", report.index_path);
    Ok(())
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn unknown_subcommand_is_an_error() {
        let home = tempfile::tempdir().unwrap();
        let err = super::run(home.path(), &["bogus".to_string()])
            .await
            .unwrap_err();
        assert!(err.to_string().contains("Unknown subcommand 'bogus'"));
    }

    #[tokio::test]
    async fn without_a_runtime_it_says_how_to_start_one() {
        let home = tempfile::tempdir().unwrap();
        let err = super::run(home.path(), &[]).await.unwrap_err();
        assert!(
            err.to_string().contains("No Jeeves Runtime is running"),
            "{err}"
        );
    }
}
