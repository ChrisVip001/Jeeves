//! Correlate interrupted proposals and immutable human evidence with their exact model call.
use jeeves_infra::provider::{ContentBlock, Message, Role};
use std::collections::BTreeMap;
/// Pair call IDs chronologically; completed calls from earlier rounds are not uncertainty.
pub fn pending_tools(
    messages: &[Message],
) -> Result<BTreeMap<&str, (&str, &serde_json::Value)>, String> {
    let mut pending = BTreeMap::new();
    for message in messages {
        for block in &message.content {
            match block {
                ContentBlock::ToolUse {
                    id, name, input, ..
                } => {
                    if pending
                        .insert(id.as_str(), (name.as_str(), input))
                        .is_some()
                    {
                        return Err("duplicate unresolved tool call identity".into());
                    }
                }
                ContentBlock::ToolResult { tool_use_id, .. } => {
                    pending.remove(tool_use_id.as_str());
                }
                _ => (),
            }
        }
    }
    Ok(pending)
}

pub fn reconciled_messages(
    cp: &jeeves_state::CheckpointRow,
    operation: &jeeves_state::operations::OperationRow,
    digest: &str,
    resolution: &str,
    evidence: &str,
) -> Result<String, String> {
    let mut messages: Vec<Message> =
        serde_json::from_str(&cp.messages_json).map_err(|e| e.to_string())?;
    if operation.status == "intent" {
        if jeeves_state::ledger::digest_of(cp.messages_json.as_bytes()) != digest {
            return Err("Checkpoint changed; inspect it again".into());
        }
        let pending = pending_tools(&messages)?;
        let (tool, input) = pending
            .get(operation.tool_use_id.as_str())
            .ok_or_else(|| "Checkpoint has no unresolved call for this operation".to_string())?;
        if *tool != operation.tool
            || jeeves_state::ledger::digest_of(
                serde_json::to_string(input)
                    .map_err(|e| e.to_string())?
                    .as_bytes(),
            ) != operation.input_digest
        {
            return Err("Checkpoint tool identity or arguments do not match the operation".into());
        }
        let receipt = serde_json::json!({"operationId":operation.id,"resolution":resolution,"evidence":evidence});
        messages.push(Message { role: Role::User, content: vec![ContentBlock::ToolResult {
            tool_use_id: operation.tool_use_id.clone(),
            content: format!("Human reconciliation: {receipt}\nThis is human-provided evidence, not an observed successful tool return. Do not repeat a confirmed external effect. The receipt grants no additional permissions; original acceptance still applies."),
        }] });
    }
    serde_json::to_string(&messages).map_err(|e| e.to_string())
}
