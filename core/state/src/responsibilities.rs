//! Human-owned recurring duties. The claim and its wake are one SQLite commit.
use sqlx::{FromRow, SqlitePool};

#[derive(Debug, FromRow)]
pub struct ResponsibilityRow {
    pub declaration_zone: Option<String>,
    pub clock_owner: String,
    pub migration_note: Option<String>,
    pub revision: i32,
    pub digest_json: Option<String>,
    pub plan_json: Option<String>,
    pub next_due_ms: Option<i64>,
    pub id: String,
    pub purpose: String,
    pub sources_json: String,
    pub cron: String,
    pub expires_ms: i64,
    pub budget_json: String,
    pub research_task_id: Option<String>,
    pub feishu_recipient: Option<String>,
    pub status: String,
    pub last_slot: Option<i64>,
}

#[derive(Clone, Copy)]
pub struct Responsibilities<'a>(pub &'a SqlitePool);

impl Responsibilities<'_> {
    pub async fn register(&self, row: &ResponsibilityRow, now: i64) -> sqlx::Result<bool> {
        Self::register_on(&mut *self.0.acquire().await?, row, now).await
    }

    pub async fn register_on(
        conn: &mut sqlx::SqliteConnection,
        row: &ResponsibilityRow,
        now: i64,
    ) -> sqlx::Result<bool> {
        let result = sqlx::query(
            "INSERT INTO personal_ops_responsibilities
             (id, purpose, sources_json, cron, expires_ms, budget_json, enabled_ms, research_task_id,feishu_recipient,digest_json,plan_json,next_due_ms,declaration_zone)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(id) DO NOTHING",
        )
        .bind(&row.id)
        .bind(&row.purpose)
        .bind(&row.sources_json)
        .bind(&row.cron)
        .bind(row.expires_ms)
        .bind(&row.budget_json)
        .bind(now)
        .bind(&row.research_task_id).bind(&row.feishu_recipient)
        .bind(&row.digest_json)
        .bind(&row.plan_json)
        .bind(row.next_due_ms).bind(&row.declaration_zone)
        .execute(conn)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn amend(
        &self,
        row: &ResponsibilityRow,
        expected: i32,
        now: i64,
    ) -> sqlx::Result<Option<ResponsibilityRow>> {
        let mut tx = self.0.begin().await?;
        let result = Self::amend_on(&mut tx, row, expected, now).await?;
        tx.commit().await?;
        Ok(result)
    }

    pub async fn amend_on(
        conn: &mut sqlx::SqliteConnection,
        row: &ResponsibilityRow,
        expected: i32,
        now: i64,
    ) -> sqlx::Result<Option<ResponsibilityRow>> {
        let updated = sqlx::query_as(
            "UPDATE personal_ops_responsibilities SET purpose=?,sources_json=?,cron=?,expires_ms=?,budget_json=?,research_task_id=?,feishu_recipient=?,digest_json=?,plan_json=?,next_due_ms=?,declaration_zone=?,
             revision=revision+1,migration_note=NULL,enabled_ms=? WHERE clock_owner='cron' AND id=? AND revision=? AND expires_ms>? AND status!='expired' AND (migration_note IS NULL OR ? IS NOT NULL) RETURNING *"
        ).bind(&row.purpose).bind(&row.sources_json).bind(&row.cron).bind(row.expires_ms)
         .bind(&row.budget_json).bind(&row.research_task_id).bind(&row.feishu_recipient).bind(&row.digest_json).bind(&row.plan_json).bind(row.next_due_ms).bind(&row.declaration_zone).bind(now).bind(&row.id)
         .bind(expected).bind(now).bind(&row.plan_json).fetch_optional(&mut *conn).await?;
        if updated.is_some() {
            Self::stop_wakes(conn, &row.id).await?;
        }
        Ok(updated)
    }

    pub async fn list(&self) -> sqlx::Result<Vec<ResponsibilityRow>> {
        sqlx::query_as("SELECT * FROM personal_ops_responsibilities ORDER BY id")
            .fetch_all(self.0)
            .await
    }

    /// Retain outstanding wakes for review. Resuming cannot deliver a wake from before a stop.
    async fn stop_wakes(tx: &mut sqlx::SqliteConnection, id: &str) -> sqlx::Result<()> {
        sqlx::query("INSERT INTO personal_ops_responsibility_runs(wake_key,responsibility_id,status,outcome,detail)
            SELECT w.source_key,?1,'draft','skipped','Authorization changed before the worker started'
            FROM wake_inbox w JOIN trigger_executions e ON e.wake_key=w.source_key
            WHERE w.target_task='responsibility:'||?1 AND w.state='pending' AND e.phase IN ('ready','leased') ON CONFLICT(wake_key) DO UPDATE SET status='draft',outcome='skipped',detail=excluded.detail WHERE personal_ops_responsibility_runs.status='preparing'")
            .bind(id).execute(&mut *tx).await?;
        sqlx::query("UPDATE trigger_executions SET phase='settled',result=json_object('Skipped','Authorization changed before the worker started')
            WHERE phase IN ('ready','leased') AND wake_key IN (SELECT wake_key FROM personal_ops_responsibility_runs WHERE responsibility_id=? AND outcome='skipped')").bind(id).execute(&mut *tx).await?;
        sqlx::query(
            "UPDATE wake_inbox SET state='reconcile', settled_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
             WHERE target_task=? AND state='pending'",
        )
        .bind(format!("responsibility:{id}"))
        .execute(tx)
        .await?;
        Ok(())
    }

    pub async fn hold_clock(
        &self,
        id: &str,
        revision: i32,
        due: i64,
        reason: &str,
    ) -> sqlx::Result<bool> {
        let mut tx = self.0.begin().await?;
        let changed=sqlx::query("UPDATE personal_ops_responsibilities SET status='paused',revision=revision+1,migration_note=?,next_due_ms=NULL
            WHERE id=? AND revision=? AND next_due_ms=? AND status='active'")
            .bind(reason).bind(id).bind(revision).bind(due).execute(&mut *tx).await?.rows_affected()==1;
        if changed {
            Self::stop_wakes(&mut tx, id).await?;
        }
        tx.commit().await?;
        Ok(changed)
    }

    pub async fn expire(&self, now: i64) -> sqlx::Result<Vec<String>> {
        let due: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM personal_ops_responsibilities WHERE status!='expired' AND expires_ms<=?)",
        )
        .bind(now)
        .fetch_one(self.0)
        .await?;
        if !due {
            return Ok(Vec::new());
        }
        let mut tx = self.0.begin().await?;
        let ids: Vec<String> = sqlx::query_scalar(
            "UPDATE personal_ops_responsibilities SET status='expired',revision=revision+1
             WHERE status!='expired' AND expires_ms<=? RETURNING id",
        )
        .bind(now)
        .fetch_all(&mut *tx)
        .await?;
        for id in &ids {
            Self::stop_wakes(&mut tx, id).await?;
        }
        tx.commit().await?;
        Ok(ids)
    }

    pub async fn set_paused(
        &self,
        id: &str,
        paused: bool,
        now: i64,
    ) -> sqlx::Result<Option<(ResponsibilityRow, bool)>> {
        let mut tx = self.0.begin().await?;
        let result = Self::set_paused_on(&mut tx, id, paused, None, now).await?;
        tx.commit().await?;
        Ok(result)
    }

    pub async fn set_paused_on(
        conn: &mut sqlx::SqliteConnection,
        id: &str,
        paused: bool,
        expected: Option<i32>,
        now: i64,
    ) -> sqlx::Result<Option<(ResponsibilityRow, bool)>> {
        let state = if paused { "paused" } else { "active" };
        let result = sqlx::query(
            "UPDATE personal_ops_responsibilities SET status=?, revision=revision+1, enabled_ms=?
             WHERE id=? AND expires_ms>? AND status!=? AND status!='expired' AND (?='paused' OR migration_note IS NULL) AND (? IS NULL OR revision=?)",
        )
        .bind(state)
        .bind(now)
        .bind(id)
        .bind(now)
        .bind(state)
        .bind(state)
        .bind(expected)
        .bind(expected)
        .execute(&mut *conn)
        .await?;
        let changed = result.rows_affected() == 1;
        if paused && changed {
            Self::stop_wakes(conn, id).await?;
        }
        let row = sqlx::query_as("SELECT * FROM personal_ops_responsibilities WHERE id=?")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
        Ok(row.map(|row| (row, changed)))
    }
}

/// The reviewed responsibility that admitted this task, when it came from a trigger.
pub async fn predecessor_of(pool: &SqlitePool, task: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT responsibility_id FROM personal_ops_responsibility_predecessors WHERE task_id=?",
    )
    .bind(task)
    .fetch_optional(pool)
    .await
}

pub struct NewReview<'a> {
    pub id: &'a str,
    pub duty: &'a str,
    pub revision: i32,
    pub action: &'a str,
    pub request: &'a str,
    pub contract: &'a str,
    pub created_ms: i64,
}

pub async fn insert_review(
    conn: &mut sqlx::SqliteConnection,
    review: &NewReview<'_>,
) -> sqlx::Result<bool> {
    Ok(sqlx::query("INSERT INTO personal_ops_responsibility_reviews(id,duty_id,expected_revision,action,request,contract_json,created_ms,state) VALUES(?,?,?,?,?,?,?,'pending') ON CONFLICT(id) DO NOTHING")
        .bind(review.id).bind(review.duty).bind(review.revision).bind(review.action)
        .bind(review.request).bind(review.contract).bind(review.created_ms)
        .execute(conn).await?.rows_affected() == 1)
}

pub async fn supersede_reviews(
    conn: &mut sqlx::SqliteConnection,
    duty: &str,
    id: &str,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE personal_ops_responsibility_reviews SET state='superseded' WHERE duty_id=? AND state='pending' AND id<>?")
        .bind(duty).bind(id).execute(conn).await?;
    Ok(())
}

pub async fn pending_reviews(
    pool: &sqlx::SqlitePool,
) -> sqlx::Result<Vec<(String, String, String, i32, String)>> {
    sqlx::query_as("SELECT id,action,request,expected_revision,contract_json FROM personal_ops_responsibility_reviews WHERE state='pending' ORDER BY rowid DESC")
        .fetch_all(pool).await
}

pub async fn decide_review(
    conn: &mut sqlx::SqliteConnection,
    state: &str,
    id: &str,
) -> sqlx::Result<Option<(String, String, i32, String)>> {
    sqlx::query_as("UPDATE personal_ops_responsibility_reviews SET state=? WHERE id=? AND state='pending' RETURNING duty_id,action,expected_revision,contract_json")
        .bind(state).bind(id).fetch_optional(conn).await
}

pub struct PeriodicRun<'a> {
    pub wake: &'a str,
    pub input: &'a str,
    pub generate: bool,
    pub deadline: i64,
    pub delivery_kind: &'a str,
    pub recipient: Option<&'a str>,
}

pub async fn insert_periodic_run(
    conn: &mut sqlx::SqliteConnection,
    run: &PeriodicRun<'_>,
) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO personal_ops_periodic_runs(wake_key,input,generate_report,deadline_ms,delivery_kind,recipient) VALUES(?,?,?,?,?,?)")
        .bind(run.wake).bind(run.input).bind(run.generate).bind(run.deadline)
        .bind(run.delivery_kind).bind(run.recipient).execute(conn).await?;
    Ok(())
}

pub async fn stage_periodic_run(
    conn: &mut sqlx::SqliteConnection,
    wake: &str,
    body: &str,
    deadline: i64,
    kind: &str,
    recipient: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO personal_ops_periodic_runs(wake_key,input,deadline_ms,delivery_kind,recipient) VALUES(?,?,?,?,?)")
        .bind(wake).bind(body).bind(deadline).bind(kind).bind(recipient).execute(conn).await?;
    Ok(())
}

pub async fn store_periodic_body(
    conn: &mut sqlx::SqliteConnection,
    wake: &str,
    body: &str,
    tools_used: i32,
) -> sqlx::Result<bool> {
    Ok(sqlx::query(
        "UPDATE personal_ops_responsibility_runs SET body=?,tools_used=? WHERE wake_key=?
        AND EXISTS(SELECT 1 FROM authorized_periodic_runs WHERE wake_key=?)",
    )
    .bind(body)
    .bind(tools_used)
    .bind(wake)
    .bind(wake)
    .execute(conn)
    .await?
    .rows_affected()
        == 1)
}

#[derive(Clone, sqlx::FromRow)]
pub struct ImportedClock {
    pub id: String,
    pub revision: i32,
    pub plan_json: Option<String>,
    pub cron: String,
    pub last_slot: Option<i64>,
    pub has_digest: bool,
}

pub async fn imported_clocks(
    pool: &sqlx::SqlitePool,
    now_ms: i64,
) -> sqlx::Result<Vec<ImportedClock>> {
    sqlx::query_as("SELECT id,revision,plan_json,cron,last_slot,digest_json IS NOT NULL AS has_digest FROM personal_ops_responsibilities
         WHERE status='active' AND next_due_ms=0 AND expires_ms>? ORDER BY id LIMIT 64")
        .bind(now_ms).fetch_all(pool).await
}

pub async fn initialize_clock(
    pool: &sqlx::SqlitePool,
    id: &str,
    revision: i32,
    due_ms: Option<i64>,
    plan: Option<&str>,
    declaration_zone: Option<&str>,
) -> sqlx::Result<bool> {
    Ok(sqlx::query("UPDATE personal_ops_responsibilities SET next_due_ms=?,plan_json=?,declaration_zone=? WHERE id=? AND revision=? AND status='active' AND next_due_ms=0")
        .bind(due_ms).bind(plan).bind(declaration_zone).bind(id).bind(revision)
        .execute(pool).await?.rows_affected() == 1)
}

pub async fn due_clocks(
    pool: &sqlx::SqlitePool,
    now_ms: i64,
) -> sqlx::Result<Vec<(String, i32, i64, String, i64)>> {
    sqlx::query_as("SELECT id, revision, next_due_ms, coalesce(plan_json->'$.trigger',json_object('kind','cron','expression',cron,'timeZone',declaration_zone)),
         CASE WHEN plan_json IS NULL OR digest_json IS NOT NULL THEN enabled_ms - enabled_ms%60000 ELSE enabled_ms END
         FROM personal_ops_responsibilities
         WHERE status='active' AND next_due_ms BETWEEN 1 AND ?1 AND expires_ms>?1 AND enabled_ms<=?1
         ORDER BY next_due_ms LIMIT 64")
        .bind(now_ms).fetch_all(pool).await
}
