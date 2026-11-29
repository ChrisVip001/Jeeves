//! Managed task roots. A conversation never becomes an accidental shared write boundary.
use crate::task_host::{TaskHost, invalid};
use jeeves_protocol::ErrorObject;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(0);

pub fn task_id() -> String {
    format!(
        "task{}-{}",
        chrono::Utc::now().timestamp_micros(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

pub async fn allocate<H: TaskHost>(
    host: &H,
    id: &str,
    title: &str,
) -> Result<PathBuf, ErrorObject> {
    let home = host.home();
    let id = id.to_string();
    let title: String = title
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-')
        .take(32)
        .collect();
    tokio::task::spawn_blocking(move || {
        let home = home.canonicalize()?;
        let root = home.join("workspaces");
        std::fs::create_dir_all(&root)?;
        let root = root.canonicalize()?;
        if !root.starts_with(&home) {
            return Err(std::io::Error::other(
                "Managed workspaces must stay inside Jeeves home",
            ));
        }
        let name = format!(
            "{}-{}-{}",
            chrono::Local::now().format("%Y-%m-%d"),
            if title.is_empty() { "task" } else { &title },
            id
        );
        let path = root.join(name);
        std::fs::create_dir(&path)?;
        path.canonicalize()
    })
    .await
    .map_err(|e| invalid(format!("Task workspace could not be created: {e}")))?
    .map_err(|e| invalid(format!("Task workspace could not be created: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeeves_state::{Artifacts, Checkpoints, Runs, Tasks, Usage, completions::Completions};
    use sqlx::sqlite::SqlitePool;
    use std::sync::Arc;
    use tokio::sync::Mutex as AsyncMutex;

    struct HomeHost {
        pool: SqlitePool,
        home: PathBuf,
    }

    impl TaskHost for HomeHost {
        fn pool(&self) -> &SqlitePool {
            &self.pool
        }

        fn tasks(&self) -> &Tasks {
            unreachable!()
        }

        fn artifacts(&self) -> &Artifacts {
            unreachable!()
        }

        fn completions(&self) -> &Completions {
            unreachable!()
        }

        fn checkpoints(&self) -> &Checkpoints {
            unreachable!()
        }

        fn runs(&self) -> &Runs {
            unreachable!()
        }

        fn usage(&self) -> &Usage {
            unreachable!()
        }

        fn home(&self) -> PathBuf {
            self.home.clone()
        }

        fn session_write_lock(&self, _session_id: &str) -> Arc<AsyncMutex<()>> {
            unreachable!()
        }
    }

    #[tokio::test]
    async fn roots_are_unique_contained_and_created_without_a_session_directory() {
        let home = tempfile::tempdir().unwrap();
        let pool = jeeves_state::db::open(&home.path().join("state.db"))
            .await
            .unwrap();
        let host = HomeHost {
            pool,
            home: home.path().into(),
        };
        let a = allocate(&host, &task_id(), "../../报告\\计划")
            .await
            .unwrap();
        let b = allocate(&host, &task_id(), "../../报告\\计划")
            .await
            .unwrap();
        assert_ne!(a, b);
        assert!(a.starts_with(home.path().canonicalize().unwrap().join("workspaces")));
        assert!(a.is_dir());
    }
}
