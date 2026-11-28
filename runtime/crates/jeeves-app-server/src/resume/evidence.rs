use crate::{EventSink, Server};
use jeeves_provider::{ContentBlock, Message, Role};
use jeeves_state::{CheckpointRow, checkpoints::CheckpointWrite, operations::OperationSnapshot};

/// What the model reads for a read-only call the crash cut off. `Error:` settles the operation
/// as failed, which is the truth: no result was observed.
const INTERRUPTED_READ: &str = "Error: the process stopped before this read-only call returned. Nothing was changed; call it again if you still need the result.";

/// Reconstruct a committed local handoff or close an interrupted read. Any other missing
/// result stays unresolved. Persist the message and operation status together.
async fn settle_known_calls(
    server: &Server,
    row: &mut CheckpointRow,
    messages: &mut Vec<Message>,
) -> anyhow::Result<usize> {
    let pending =
        crate::task::recovery::pending_tools(messages).map_err(|e| anyhow::anyhow!(e.message))?;
    let mut settled = Vec::new();
    for (id, (tool, input)) in pending {
        let output = if jeeves_tools::permissions::proven_read_call(tool, input) {
            jeeves_evidence::ToolOutput::failure(INTERRUPTED_READ.into())
        } else if matches!(
            tool,
            crate::interaction::task_tool::NAME | "selected_price_watch"
        ) {
            let Some(receipt) =
                crate::interaction::handoff::committed_result(server, row, id, input).await?
            else {
                return Ok(0);
            };
            jeeves_evidence::ToolOutput::success(receipt)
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
    server
        .checkpoints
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

pub(super) async fn recover_messages(
    server: &Server,
    sink: &EventSink,
    row: &mut CheckpointRow,
) -> Option<Vec<Message>> {
    let Ok(mut messages) = serde_json::from_str::<Vec<Message>>(&row.messages_json) else {
        crate::task::contract::stop_recovery(
            server,
            sink,
            row,
            "Checkpoint working memory is unreadable; review the stored evidence before continuing",
        )
        .await;
        return None;
    };
    if row.status == "open" && row.start_input_json.is_none() {
        match settle_known_calls(server, row, &mut messages).await {
            Ok(0) => {}
            Ok(count) => eprintln!(
                "(jeeves) reconcile: {count} call(s) of turn {} settled from read-only status or durable handoff evidence",
                row.turn_id
            ),
            Err(error) => {
                crate::task::contract::stop_recovery(
                    server,
                    sink,
                    row,
                    &format!("Interrupted calls could not be settled: {error}"),
                )
                .await;
                return None;
            }
        }
    }
    if crate::task::recovery::require_known_messages(&messages).is_err() {
        crate::task::contract::stop_recovery(
            server,
            sink,
            row,
            "Tool outcome unknown after interruption; reconcile before retrying",
        )
        .await;
        return None;
    }
    Some(messages)
}
