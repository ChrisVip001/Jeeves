//! The per-tenant cap on the home directory (`JEEVES_HOME_MAX_MB`, 0 = none).
//!
//! Over the cap a new turn is refused; reads, exports and cleanup keep working, so the owner can
//! always make room. Stateless: the cap and the directory come from the settings of the moment.
use std::path::{Path, PathBuf};

/// `Err` carries the sentence shown to the person: how much is used, what the limit is, and
/// which setting controls it.
pub async fn check(home: PathBuf, max_mb: i32) -> Result<(), String> {
    if max_mb <= 0 {
        return Ok(());
    }
    let cap = max_mb as u64;
    let used = tokio::task::spawn_blocking(move || dir_bytes(&home))
        .await
        .unwrap_or(0);
    if used >= cap * 1024 * 1024 {
        return Err(format!(
            "the home directory uses {} MB (limit {cap} MB, JEEVES_HOME_MAX_MB); free some space before starting a new turn",
            used / (1024 * 1024)
        ));
    }
    Ok(())
}

/// Total bytes of the regular files under `path`; symlinks are not followed, unreadable entries count as 0.
fn dir_bytes(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        total += if meta.is_dir() {
            dir_bytes(&entry.path())
        } else {
            meta.len()
        };
    }
    total
}

#[cfg(test)]
#[path = "quota_tests.rs"]
mod quota_tests;
