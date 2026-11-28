//! A best-effort channel notice reserves its only send attempt before returning the frozen text.
use anyhow::{Result, ensure};
use jeeves_protocol::{ChannelNotice, ChannelNoticeAck, ChannelNoticeResponse};
use sqlx::SqlitePool;

#[derive(sqlx::FromRow)]
struct Notice {
    id: String,
    chat_id: String,
    message_id: String,
    status: String,
    title: String,
    reason: Option<String>,
}

pub(crate) async fn claim(pool: &SqlitePool, account: &str) -> Result<ChannelNoticeResponse> {
    let row: Option<Notice> = sqlx::query_as(
        "UPDATE channel_notices SET claimed_at=datetime('now') WHERE rowid=(
            SELECT n.rowid FROM channel_notices n JOIN task_sources s ON s.task_id=n.task_id
            WHERE n.account_id=? AND n.claimed_at IS NULL AND s.channel='lark' AND s.account_id=n.account_id
            AND s.chat_id=n.chat_id AND s.message_id=n.message_id ORDER BY n.rowid LIMIT 1)
         RETURNING id,chat_id,message_id,status,title,reason",
    ).bind(account).fetch_optional(pool).await?;
    let notice = row.map(|n| {
        let label = match n.status.as_str() {
            "done" => "Done",
            "failed" => "Failed",
            "cancelled" => "Cancelled",
            _ => "Needs your call",
        };
        let reason = n
            .reason
            .filter(|_| matches!(n.status.as_str(), "failed" | "needs_attention"))
            .map_or_else(String::new, |why| format!(" ({why})"));
        ChannelNotice {
            id: n.id,
            chat_id: n.chat_id,
            message_id: n.message_id,
            text: format!("{label}: {}{reason}", n.title)
                .chars()
                .take(1000)
                .collect(),
        }
    });
    Ok(ChannelNoticeResponse { notice })
}

pub(crate) async fn ack(pool: &SqlitePool, p: ChannelNoticeAck) -> Result<bool> {
    ensure!(
        !p.remote_id.trim().is_empty() && p.remote_id.len() <= 256,
        "Invalid notice message ID"
    );
    Ok(sqlx::query(
        "UPDATE channel_notices SET remote_id=? WHERE id=? AND account_id=?
        AND claimed_at IS NOT NULL AND (remote_id IS NULL OR remote_id=?)",
    )
    .bind(&p.remote_id)
    .bind(p.id)
    .bind(p.account_id)
    .bind(&p.remote_id)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn notices_survive_restart_without_replaying_an_uncertain_send() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let pool = jeeves_state::db::open(&path).await.unwrap();
        sqlx::query("INSERT INTO agent_tasks(id,title,status) VALUES('t','First run','running'),('local','No origin','running')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO task_sources(task_id,channel,account_id,chat_id,message_id,sender_id) VALUES('t','lark','app','group','origin','user')")
            .execute(&pool).await.unwrap();
        sqlx::query("UPDATE agent_tasks SET status='done'")
            .execute(&pool)
            .await
            .unwrap();
        assert!(claim(&pool, "other").await.unwrap().notice.is_none());
        sqlx::query("UPDATE agent_tasks SET status='done',title='Changed later' WHERE id='t'")
            .execute(&pool)
            .await
            .unwrap();
        let (a, b) = tokio::join!(claim(&pool, "app"), claim(&pool, "app"));
        let notices: Vec<_> = [a.unwrap().notice, b.unwrap().notice]
            .into_iter()
            .flatten()
            .collect();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].text, "Done: First run");
        let lost = &notices[0].id;
        pool.close().await;
        let pool = jeeves_state::db::open(&path).await.unwrap();
        assert!(claim(&pool, "app").await.unwrap().notice.is_none());
        sqlx::query("UPDATE agent_tasks SET status='running' WHERE id='t'")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE agent_tasks SET status='done' WHERE id='t'")
            .execute(&pool)
            .await
            .unwrap();
        let next = claim(&pool, "app").await.unwrap().notice.unwrap();
        assert_ne!(&next.id, lost);
        assert_eq!(
            (
                next.chat_id.as_str(),
                next.message_id.as_str(),
                next.text.as_str()
            ),
            ("group", "origin", "Done: Changed later")
        );
        for (account, remote, expected) in [
            ("other", "m2", false),
            ("app", "m2", true),
            ("app", "m2", true),
            ("app", "another", false),
        ] {
            assert_eq!(
                ack(
                    &pool,
                    ChannelNoticeAck {
                        account_id: account.into(),
                        id: next.id.clone(),
                        remote_id: remote.into()
                    }
                )
                .await
                .unwrap(),
                expected
            );
        }
        let unknown: Option<String> =
            sqlx::query_scalar("SELECT remote_id FROM channel_notices WHERE id=?")
                .bind(lost)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(unknown.is_none());
    }
}
