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
    let changed=sqlx::query("INSERT INTO trigger_executions(wake_key,kind,input) VALUES(?,?,?)
        ON CONFLICT(wake_key) DO UPDATE SET input=excluded.input WHERE kind=excluded.kind AND input=excluded.input")
        .bind(key).bind(kind).bind(input).execute(conn).await?;
    ensure!(
        changed.rows_affected() == 1,
        "Occurrence already bound to a different assignment"
    );
    Ok(())
}

pub async fn pending(pool: &SqlitePool, kind: &str) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar("SELECT e.wake_key FROM trigger_executions e WHERE kind=? AND
        (phase IN ('ready','prepared') OR (phase IN ('leased','executing') AND lease_until<=unixepoch()))
        AND (kind='cron' OR EXISTS(SELECT 1 FROM responsibility_runs r WHERE r.wake_key=e.wake_key AND r.status='preparing'))
        ORDER BY e.rowid LIMIT 64").bind(kind).fetch_all(pool).await?)
}

async fn claim(pool: &SqlitePool, key: &str) -> Result<Option<i64>> {
    Ok(sqlx::query_scalar("UPDATE trigger_executions SET phase='leased',generation=generation+1,lease_until=unixepoch()+30
        WHERE wake_key=? AND (phase='ready' OR (phase='leased' AND lease_until<=unixepoch())) RETURNING generation")
        .bind(key).fetch_optional(pool).await?)
}

async fn start(pool: &SqlitePool, key: &str, generation: i64) -> Result<bool> {
    Ok(sqlx::query("UPDATE trigger_executions SET phase='executing',started_ms=CAST(unixepoch('subsec')*1000 AS INTEGER) WHERE wake_key=? AND generation=? AND phase='leased' AND lease_until>unixepoch()")
        .bind(key).bind(generation).execute(pool).await?.rows_affected()==1)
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
                    let renewed=sqlx::query("UPDATE trigger_executions SET lease_until=unixepoch()+30 WHERE wake_key=? AND generation=? AND phase='executing' AND lease_until>unixepoch()
                        AND (kind='cron' OR EXISTS(SELECT 1 FROM wake_inbox w JOIN responsibilities r ON w.target_task='responsibility:'||r.id
                            WHERE w.source_key=trigger_executions.wake_key AND w.state='pending' AND r.status='active' AND r.revision=w.responsibility_revision AND r.expires_ms>unixepoch('subsec')*1000
                            AND started_ms>(unixepoch('subsec')-90)*1000))")
                        .bind(key).bind(generation).execute(pool).await?;
                    ensure!(renewed.rows_affected()==1,"Trigger lease expired, authorization changed or preparation stalled; stopped before delivery");
                }
            }
        };
        let changed=sqlx::query("UPDATE trigger_executions SET phase='prepared',result=? WHERE wake_key=? AND generation=? AND phase='executing' AND lease_until>unixepoch()")
            .bind(serde_json::to_string(&result)?).bind(key).bind(generation).execute(pool).await?;
        ensure!(
            changed.rows_affected() == 1,
            "Expired trigger worker cannot commit its result"
        );
    } else {
        let review = Product::Review(
            "Execution interrupted after dispatch; verify the outcome before any further action"
                .into(),
        );
        sqlx::query("UPDATE trigger_executions SET phase='prepared',result=CASE WHEN completed_reply IS NULL THEN ? ELSE json_object('Body',json_object('body',completed_reply,'tools',0)) END
            WHERE wake_key=? AND phase='executing' AND lease_until<=unixepoch()")
            .bind(serde_json::to_string(&review)?).bind(key).execute(pool).await?;
    }
    Ok(())
}

/// Consume the prepared result in the same transaction as its receiver handoff or skip receipt.
pub async fn project_on(conn: &mut SqliteConnection, key: &str) -> Result<Option<Product>> {
    let result:Option<String>=sqlx::query_scalar("UPDATE trigger_executions SET phase='settled' WHERE wake_key=? AND phase='prepared' RETURNING result")
        .bind(key).fetch_optional(conn).await?;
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
