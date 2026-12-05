//! Rebuild interrupted reads and proven local effects before deciding whether a run can proceed.
use anyhow::{Context, Result};
use jeeves_model::{ContentBlock, Message, Role};
use jeeves_state::{CheckpointRow, checkpoints::CheckpointWrite, operations::OperationSnapshot};
use std::collections::BTreeMap;

pub async fn messages(
    pool: &sqlx::SqlitePool,
    row: &mut CheckpointRow,
    evidence: &BTreeMap<String, String>,
) -> Result<Vec<Message>> {
    let mut messages: Vec<Message> = serde_json::from_str(&row.messages_json).context(
        "Checkpoint working memory is unreadable; review the stored evidence before continuing",
    )?;
    if row.status == "open" && row.start_input_json.is_none() {
        let count = settle_known_calls(pool, evidence, row, &mut messages)
            .await
            .context("Interrupted calls could not be settled")?;
        if count > 0 {
            eprintln!(
                "(jeeves) restored {count} interrupted operations for turn {}",
                row.turn_id
            );
        }
    }
    crate::lifecycle::require_known_messages(&messages)
        .context("Tool outcome unknown after interruption; reconcile before retrying")?;
    if let Some(run) = row.run_id.as_deref() {
        jeeves_state::operations::require_settled(&mut *pool.acquire().await?, run).await?;
    }
    Ok(messages)
}

/// What the model reads for a read-only call the crash cut off. `Error:` settles the operation
/// as failed, which is the truth: no result was observed.
const INTERRUPTED_READ: &str = "Error: the process stopped before this read-only call returned. Nothing was changed; call it again if you still need the result.";

/// Reconstruct a committed local handoff or close an interrupted read. Any other missing
/// result stays unresolved. Persist the message and operation status together.
async fn settle_known_calls(
    pool: &sqlx::SqlitePool,
    evidence: &std::collections::BTreeMap<String, String>,
    row: &mut CheckpointRow,
    messages: &mut Vec<Message>,
) -> anyhow::Result<usize> {
    let pending = crate::recovery::pending_tools(messages).map_err(anyhow::Error::msg)?;
    let mut settled = Vec::new();
    for (id, (tool, input)) in pending {
        let output = if jeeves_tools::permissions::proven_read_call(tool, input) {
            jeeves_kernel::evidence::ToolOutput::failure(INTERRUPTED_READ.into())
        } else if let Some(receipt) = evidence.get(id) {
            jeeves_kernel::evidence::ToolOutput::success(receipt.clone())
        } else {
            return Ok(0);
        };
        settled.push((id.to_owned(), tool.to_owned(), input.clone(), output));
    }
    if settled.is_empty() {
        return Ok(0);
    }
    let results = settled
        .iter()
        .map(|(id, _, _, output)| ContentBlock::ToolResult {
            tool_use_id: id.clone(),
            content: output.text.clone(),
        });
    match messages.last_mut() {
        Some(last) if last.role == Role::User => last.content.extend(results),
        _ => messages.push(Message {
            role: Role::User,
            content: results.collect(),
        }),
    }
    if let [.., proposal, response] = messages.as_mut_slice() {
        response.content.sort_by_cached_key(|result| match result {
            ContentBlock::ToolResult { tool_use_id, .. } => proposal
                .content
                .iter()
                .position(
                    |block| matches!(block, ContentBlock::ToolUse { id, .. } if id == tool_use_id),
                )
                .unwrap_or(usize::MAX),
            _ => usize::MAX,
        });
    }
    let messages_json = serde_json::to_string(messages)?;
    let operations: Vec<OperationSnapshot> = match row.round_id {
        Some(_) => settled
            .iter()
            .map(|(id, name, input, output)| OperationSnapshot {
                position: None,
                proposed_only: false,
                tool_use_id: id.clone(),
                tool: name.clone(),
                input_json: input.to_string(),
                output: Some(output.clone()),
            })
            .collect(),
        None => Vec::new(),
    };
    jeeves_state::Checkpoints::new(pool.clone())
        .save_with_operations(
            CheckpointWrite {
                turn_id: &row.turn_id,
                session_id: &row.session_id,
                user_message: &row.user_message,
                messages_json: &messages_json,
                iterations: row.iterations,
                usage_json: &row.usage_json,
                run_id: row.run_id.as_deref(),
                round_id: row.round_id.as_deref(),
                round_no: row.round_no,
            },
            &operations,
        )
        .await?;
    row.messages_json = messages_json;
    Ok(settled.len())
}

/// Apply the automatic-recovery age limit after checking that it cannot hide a pending effect.
pub async fn expire_stale(pool: &sqlx::SqlitePool, row: &CheckpointRow) -> Result<bool> {
    if let Some(run) = &row.run_id {
        crate::lifecycle::require_known(row)?;
        jeeves_state::operations::require_settled(&mut *pool.acquire().await?, run).await?;
        if let Some(owner) = crate::lifecycle::recovery_owner(pool, row).await? {
            let task = jeeves_state::Tasks::new(pool.clone())
                .get(&owner.task_id)
                .await?
                .context("Missing task for a stale checkpoint")?;
            if task.status.is_open()
                && task.status != jeeves_state::TaskStatus::NeedsAttention
                && matches!(jeeves_verify::budget::budget_remaining(&task), Ok(true))
            {
                return Ok(false);
            }
        }
    }
    let changed = jeeves_state::Checkpoints::new(pool.clone())
        .abandon_if_unchanged(row)
        .await?;
    if !changed {
        eprintln!(
            "(jeeves) skipped stale recovery snapshot for {}; its checkpoint changed",
            row.turn_id
        );
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::expire_stale;
    use jeeves_state::Checkpoints;

    async fn checkpoint(pool: &sqlx::SqlitePool, status: &str) -> jeeves_state::CheckpointRow {
        Checkpoints::new(pool.clone())
            .save("turn1", "s1", "go", "[]", 1, "{}", None)
            .await
            .expect("save checkpoint");
        let mut row = Checkpoints::new(pool.clone())
            .get("turn1")
            .await
            .expect("read checkpoint")
            .expect("checkpoint exists");
        row.status = status.into();
        row
    }

    #[tokio::test]
    async fn a_checkpoint_without_a_run_expires_even_when_marked_open() {
        let dir = tempfile::tempdir().expect("temp dir");
        let pool = jeeves_state::open(&dir.path().join("state.db"))
            .await
            .expect("open store");
        let row = checkpoint(&pool, "open").await;
        assert!(
            expire_stale(&pool, &row)
                .await
                .expect("settle stale checkpoint")
        );
        let settled = Checkpoints::new(pool.clone())
            .get("turn1")
            .await
            .expect("read back")
            .expect("the row stays for the ledger");
        assert_eq!(settled.status, "abandoned");
    }

    #[tokio::test]
    async fn a_changed_checkpoint_is_not_abandoned_by_a_stale_reader() {
        let dir = tempfile::tempdir().expect("temp dir");
        let pool = jeeves_state::open(&dir.path().join("state.db"))
            .await
            .expect("open store");
        let stale = checkpoint(&pool, "open").await;
        Checkpoints::new(pool.clone())
            .save("turn1", "s1", "go", "[fresh]", 2, "{}", None)
            .await
            .expect("a newer process moved the checkpoint forward");
        assert!(
            expire_stale(&pool, &stale)
                .await
                .expect("settle stale checkpoint")
        );
        let live = Checkpoints::new(pool.clone())
            .get("turn1")
            .await
            .expect("read back")
            .expect("the fresh checkpoint survives");
        assert_eq!(live.messages_json, "[fresh]");
    }
}
