//! A durable occurrence owns one preparation attempt and a replayable result projection.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqlitePool};
use std::future::Future;

#[derive(Serialize, Deserialize, Debug)]
pub enum Product {
    Body { body: String, tools: i32 },
    Skipped(String),
    Blocked(String),
    Review(String),
}

pub async fn bind(conn: &mut SqliteConnection, key: &str, kind: &str, input: &str) -> Result<()> {
    jeeves_state::triggers::bind(conn, key, kind, input).await
}

pub async fn pending(pool: &SqlitePool, kind: &str) -> Result<Vec<String>> {
    jeeves_state::triggers::pending(pool, kind).await
}

async fn claim(pool: &SqlitePool, key: &str) -> Result<Option<i64>> {
    jeeves_state::triggers::claim(pool, key).await
}

async fn start(pool: &SqlitePool, key: &str, generation: i64) -> Result<bool> {
    jeeves_state::triggers::start(pool, key, generation).await
}

/// An expired dispatched attempt is never retried. Known full cron replies survive settlement loss.
pub async fn drive(
    pool: &SqlitePool,
    key: &str,
    execute: impl Future<Output = Result<Product>>,
) -> Result<()> {
    if let Some(generation) = claim(pool, key).await? {
        if !start(pool, key, generation).await? {
            return Ok(());
        }
        tokio::pin!(execute);
        let result = loop {
            tokio::select! {
                result=&mut execute=>break result.unwrap_or_else(|error|Product::Review(format!("{error:#}"))),
                ()=tokio::time::sleep(std::time::Duration::from_secs(8))=>{
                    let renewed=jeeves_state::triggers::renew(pool,key,generation).await?;
                    ensure!(renewed,"Trigger lease expired, authorization changed or preparation stalled; stopped before delivery");
                }
            }
        };
        let changed = jeeves_state::triggers::prepare(
            pool,
            key,
            generation,
            &serde_json::to_string(&result)?,
        )
        .await?;
        ensure!(changed, "Expired trigger worker cannot commit its result");
    } else {
        let review = Product::Review(
            "Execution interrupted after dispatch; verify the outcome before any further action"
                .into(),
        );
        jeeves_state::triggers::interrupt_expired(pool, key, &serde_json::to_string(&review)?)
            .await?;
    }
    Ok(())
}

/// Consume the prepared result in the same transaction as its receiver handoff or skip receipt.
pub async fn project_on(conn: &mut SqliteConnection, key: &str) -> Result<Option<Product>> {
    let result = jeeves_state::triggers::take_prepared_on(conn, key).await?;
    Ok(result.map(|s| serde_json::from_str(&s)).transpose()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    async fn fixture() -> (tempfile::TempDir, SqlitePool) {
        let home = tempfile::tempdir().unwrap();
        let pool = jeeves_state::open(&home.path().join("state.db"))
            .await
            .unwrap();
        jeeves_state::WakeInbox::new(pool.clone())
            .wake("wake", "fixture", "")
            .await
            .unwrap();
        bind(&mut pool.acquire().await.unwrap(), "wake", "action", "{}")
            .await
            .unwrap();
        (home, pool)
    }

    #[tokio::test]
    async fn stale_owner_and_duplicate_drive_cannot_execute_or_project_twice() {
        let (_home, pool) = fixture().await;
        let old = claim(&pool, "wake").await.unwrap().unwrap();
        sqlx::query("UPDATE trigger_executions SET lease_until=0")
            .execute(&pool)
            .await
            .unwrap();
        let calls = AtomicUsize::new(0);
        let drive_one = || {
            drive(&pool, "wake", async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(Product::Body {
                    body: "delivered".into(),
                    tools: 0,
                })
            })
        };
        let (a, b) = tokio::join!(drive_one(), drive_one());
        a.unwrap();
        b.unwrap();
        assert!(!start(&pool, "wake", old).await.unwrap());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let mut crash = pool.begin().await.unwrap();
        assert!(project_on(&mut crash, "wake").await.unwrap().is_some());
        crash.rollback().await.unwrap();
        let mut retry = pool.begin().await.unwrap();
        assert!(matches!(
            project_on(&mut retry, "wake").await.unwrap(),
            Some(Product::Body { .. })
        ));
        retry.commit().await.unwrap();
        assert!(
            project_on(&mut pool.acquire().await.unwrap(), "wake")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn worker_returning_after_dispatch_expiry_cannot_replace_review() {
        let (_home, pool) = fixture().await;
        let (entered, active) = tokio::sync::oneshot::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let old = drive(&pool, "wake", async {
            entered.send(()).unwrap();
            wait.await.unwrap();
            Ok(Product::Body {
                body: "late".into(),
                tools: 0,
            })
        });
        let recovery = async {
            active.await.unwrap();
            sqlx::query("UPDATE trigger_executions SET lease_until=0")
                .execute(&pool)
                .await
                .unwrap();
            drive(&pool, "wake", async {
                panic!("replayed dispatched execution")
            })
            .await
            .unwrap();
            release.send(()).unwrap();
        };
        let (returned, ()) = tokio::join!(old, recovery);
        assert!(returned.is_err());
        assert!(matches!(
            project_on(&mut pool.acquire().await.unwrap(), "wake")
                .await
                .unwrap(),
            Some(Product::Review(_))
        ));
    }
}
