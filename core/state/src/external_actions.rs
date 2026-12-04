//! Frozen external actions, dispatch claims and receiver evidence.
use anyhow::{Result, ensure};
use sqlx::SqlitePool;

pub struct ExternalAction {
    pool: SqlitePool,
    pub id: String,
}

impl ExternalAction {
    /// Identical task envelopes have one dispatch right, including across runs or recovery.
    pub async fn queue(
        pool: SqlitePool,
        run: &str,
        account: &str,
        envelope: &str,
    ) -> Result<(Self, bool)> {
        let task = crate::Runs::new(pool.clone())
            .get(run)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Unknown external action run"))?
            .task_id;
        let key = serde_json::to_vec(&(&task, account, envelope))?;
        let id = format!("effect-{}", crate::ledger::digest_of(&key));
        let fresh = sqlx::query("INSERT INTO external_actions(id,task_id,account,envelope,state) VALUES(?,?,?,?,'queued') ON CONFLICT(id) DO NOTHING")
            .bind(&id).bind(task).bind(account).bind(envelope).execute(&pool).await?.rows_affected() == 1;
        Ok((Self { pool, id }, fresh))
    }

    /// New turns can deliberately repeat a delivery after a known outcome. An unsettled
    /// envelope or a replayed invocation keeps its original dispatch right.
    pub async fn standalone(
        pool: SqlitePool,
        session: &str,
        call: &str,
        account: &str,
        envelope: &str,
    ) -> Result<(Self, bool)> {
        let key = serde_json::to_vec(&(session, account, call))?;
        let id = format!("chat-effect-{}", crate::ledger::digest_of(&key));
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let previous: Option<(String, String)> = sqlx::query_as("SELECT id,envelope FROM external_actions WHERE id=? OR (session_id=? AND account=? AND envelope=? AND state IN ('queued','started','unknown')) LIMIT 1")
            .bind(&id).bind(session).bind(account).bind(envelope).fetch_optional(&mut *tx).await?;
        if let Some((id, frozen)) = previous {
            ensure!(
                frozen == envelope,
                "Invocation already bound to another envelope"
            );
            tx.commit().await?;
            return Ok((Self { pool, id }, false));
        }
        sqlx::query("INSERT INTO external_actions(id,session_id,account,envelope,state) VALUES(?,?,?,?,'queued')")
            .bind(&id).bind(session).bind(account).bind(envelope).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok((Self { pool, id }, true))
    }

    pub async fn state(&self) -> Result<String> {
        Ok(
            sqlx::query_scalar("SELECT state FROM external_actions WHERE id=?")
                .bind(&self.id)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    pub async fn graph(&self) -> Result<(String, Option<String>, Option<String>)> {
        Ok(sqlx::query_as(
            "SELECT state,workflow_revision,workflow_cursor FROM external_actions WHERE id=?",
        )
        .bind(&self.id)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn pin(&self, revision: &str) -> Result<()> {
        let n = sqlx::query("UPDATE external_actions SET workflow_revision=? WHERE id=? AND (workflow_revision=? OR (workflow_revision IS NULL AND state='queued'))")
            .bind(revision).bind(&self.id).bind(revision).execute(&self.pool).await?.rows_affected();
        ensure!(n == 1, "External workflow changed since admission");
        Ok(())
    }

    pub async fn dispatch_graph(&self, revision: &str, cursor: &str) -> Result<bool> {
        Ok(sqlx::query("UPDATE external_actions SET state='started',workflow_cursor=? WHERE id=? AND state='queued' AND workflow_revision=?")
            .bind(cursor).bind(&self.id).bind(revision).execute(&self.pool).await?.rows_affected() == 1)
    }

    pub async fn confirm_graph(&self, revision: &str, cursor: &str, proof: &str) -> Result<bool> {
        Ok(sqlx::query("UPDATE external_actions SET state='confirmed',provider_evidence=?,workflow_cursor=? WHERE id=? AND state IN ('started','unknown') AND workflow_revision=?")
            .bind(proof).bind(cursor).bind(&self.id).bind(revision).execute(&self.pool).await?.rows_affected() == 1)
    }

    pub async fn reference(&self) -> Result<Option<String>> {
        Ok(
            sqlx::query_scalar("SELECT receiver_reference FROM external_actions WHERE id=?")
                .bind(&self.id)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    pub async fn record_reference(&self, reference: &str) -> Result<()> {
        let changed=sqlx::query("UPDATE external_actions SET receiver_reference=? WHERE id=? AND state='started' AND receiver_reference IS NULL").bind(reference).bind(&self.id).execute(&self.pool).await?.rows_affected();
        ensure!(changed == 1, "External action lost its dispatch claim");
        Ok(())
    }
    pub async fn confirmation(&self) -> Result<Option<String>> {
        Ok(
            sqlx::query_scalar("SELECT provider_evidence FROM external_actions WHERE id=?")
                .bind(&self.id)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    pub async fn claim(&self) -> Result<bool> {
        self.change("queued", "started").await
    }

    pub async fn deny(&self) -> Result<()> {
        self.change("queued", "unapproved").await?;
        Ok(())
    }

    pub async fn to_draft(&self) -> Result<bool> {
        self.change("queued", "draft").await
    }

    pub async fn draft_task(pool: &SqlitePool, task_id: &str) -> Result<bool> {
        Ok(sqlx::query(
            "UPDATE external_actions SET state='draft' WHERE task_id=? AND state='queued'",
        )
        .bind(task_id)
        .execute(pool)
        .await?
        .rows_affected()
            > 0)
    }

    pub async fn settle(&self, outcome: &str) -> Result<()> {
        ensure!(
            self.change("started", outcome).await?,
            "SMTP action lost its claim"
        );
        Ok(())
    }

    async fn change(&self, from: &str, to: &str) -> Result<bool> {
        Ok(
            sqlx::query("UPDATE external_actions SET state=? WHERE id=? AND state=?")
                .bind(to)
                .bind(&self.id)
                .bind(from)
                .execute(&self.pool)
                .await?
                .rows_affected()
                == 1,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn add(pool: &SqlitePool, id: &str) -> ExternalAction {
        crate::Tasks::new(pool.clone())
            .create(crate::NewTask {
                id,
                session_id: Some("main"),
                title: id,
                goal_condition: None,
                goal_draft: None,
                acceptance_json: "[]",
                budget_json: "{}",
                cwd: None,
                max_rounds: 1,
                tier: None,
            })
            .await
            .unwrap();
        crate::Runs::new(pool.clone())
            .start(id, id, None, None)
            .await
            .unwrap();
        ExternalAction::queue(pool.clone(), id, "fixture", "synthetic envelope")
            .await
            .unwrap()
            .0
    }

    #[tokio::test]
    async fn replayed_chat_call_and_new_approved_call_are_distinct_after_acceptance() {
        let home = tempfile::tempdir().unwrap();
        let pool = crate::open(&home.path().join("state.db")).await.unwrap();
        let queue =
            |call| ExternalAction::standalone(pool.clone(), "chat", call, "account", "synthetic");
        let (first, fresh) = queue("round-1:call").await.unwrap();
        assert!(fresh && first.claim().await.unwrap());
        assert!(!queue("round-2:call").await.unwrap().1);
        first.settle("confirmed").await.unwrap();
        let (replayed, fresh) = queue("round-1:call").await.unwrap();
        assert!(!fresh);
        assert_eq!(replayed.id, first.id);
        assert!(queue("round-2:call").await.unwrap().1);
    }

    #[tokio::test]
    async fn simultaneous_claim_and_draft_have_one_winner() {
        let home = tempfile::tempdir().unwrap();
        let pool = crate::open(&home.path().join("state.db")).await.unwrap();
        for n in 0..12 {
            let id = format!("task-{n}");
            let action = add(&pool, &id).await;
            let (claim, drafted) = tokio::join!(action.claim(), action.to_draft());
            let claimed = claim.unwrap();
            assert_eq!(drafted.unwrap(), !claimed);
            assert_eq!(
                action.state().await.unwrap(),
                if claimed { "started" } else { "draft" }
            );
        }
        for state in ["confirmed", "unknown", "rejected"] {
            let action = add(&pool, state).await;
            assert!(action.claim().await.unwrap());
            assert!(!action.to_draft().await.unwrap());
            action.settle(state).await.unwrap();
            assert!(!action.to_draft().await.unwrap());
            assert!(!action.claim().await.unwrap());
        }
    }
}
