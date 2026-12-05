//! Episodic memory: things that happened, with dates.

use anyhow::Result;
use sqlx::sqlite::SqlitePool;

use crate::fts::{SearchSpec, search_fts};

const EPISODE_SEARCH: SearchSpec<'_> = SearchSpec {
    cols: "id, happened_at, summary, created_at",
    fts_cols: "r.id, r.happened_at, r.summary, r.created_at",
    table: "scoped_episodes",
    fts_table: "episodes_fts",
    cjk_cols: &["summary"],
    cjk_order: "happened_at DESC, id DESC",
    like_where: "summary LIKE ? OR happened_at LIKE ?",
    like_order: "happened_at DESC, id DESC",
};

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct EpisodeRow {
    pub id: i64,
    /// ISO 8601 date.
    pub happened_at: String,
    pub summary: String,
    pub created_at: Option<String>,
}

sqlite_store!(Episodes);

impl Episodes {
    pub async fn add(&self, happened_at: &str, summary: &str) -> Result<i64> {
        let id = sqlx::query_scalar::<_, i64>(
            "INSERT INTO episodes (layer, happened_at, summary) VALUES ((SELECT name FROM memory_layer), ?, ?) RETURNING id",
        )
        .bind(happened_at)
        .bind(summary)
        .fetch_one(&self.pool)
        .await?;
        Ok(id)
    }

    /// One immutable summary per unchanged extraction context, including after a crash.
    pub async fn add_consolidated(
        &self,
        happened_at: &str,
        summary: &str,
        source_refs: &[String],
    ) -> Result<bool> {
        let (_, refs_json, digest) =
            crate::facts::canonical_source_refs(source_refs, "episode", true)?;
        let mut tx = self.pool.begin().await?;
        let inserted = sqlx::query("INSERT INTO memory_episode_contexts(context_digest,source_refs_json) VALUES((SELECT name FROM memory_layer)||':'||?,?) ON CONFLICT DO NOTHING")
            .bind(&digest).bind(refs_json).execute(&mut *tx).await?.rows_affected();
        if inserted == 0 {
            tx.commit().await?;
            eprintln!(
                "(jeeves) episode source batch already summarized; no duplicate episode written"
            );
            return Ok(false);
        }
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO episodes(layer,happened_at,summary) VALUES((SELECT name FROM memory_layer),?,?) RETURNING id",
        )
        .bind(happened_at)
        .bind(summary)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("UPDATE memory_episode_contexts SET episode_id=? WHERE context_digest=(SELECT name FROM memory_layer)||':'||?")
            .bind(id)
            .bind(digest)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Same as `Facts::search`: FTS5 (trigram) first, fall back to LIKE on no hits.
    pub async fn search(&self, query: &str, top_k: u32) -> Result<Vec<EpisodeRow>> {
        search_fts(&self.pool, &EPISODE_SEARCH, query, top_k).await
    }

    /// Most recent events, ignoring the query — powers "what did we talk about last time".
    pub async fn recent(&self, limit: u32) -> Result<Vec<EpisodeRow>> {
        sqlx::query_as::<_, EpisodeRow>(
            "SELECT id, happened_at, summary, created_at
             FROM scoped_episodes ORDER BY happened_at DESC, id DESC LIMIT ?",
        )
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(Into::into)
    }

    /// Delete one episode by id. A trigger keeps the FTS index in sync.
    pub async fn delete(&self, id: i64) -> Result<bool> {
        let done = sqlx::query(
            "DELETE FROM episodes WHERE layer=(SELECT name FROM memory_layer) AND id = ?",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }
}
