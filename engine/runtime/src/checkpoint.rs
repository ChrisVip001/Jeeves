//! Commit the admitted operations, observations and model cursor in one SQLite boundary.
pub async fn record(
    checkpoints: &jeeves_state::Checkpoints,
    turn_id: &str,
    session: &str,
    user_message: &str,
    run: Option<&str>,
    round_no: i32,
    cp: crate::agent_loop::Checkpoint,
) -> Result<String, String> {
    let messages_json = serde_json::to_string(&cp.messages)
        .map_err(|e| format!("cannot serialize checkpoint messages: {e}"))?;
    let usage_json = serde_json::to_string(&cp.usage)
        .map_err(|e| format!("cannot serialize checkpoint usage: {e}"))?;
    let operations: Vec<_> = cp
        .operations
        .into_iter()
        .map(|operation| jeeves_state::operations::OperationSnapshot {
            position: Some(operation.position),
            proposed_only: operation.proposed_only,
            tool_use_id: operation.tool_use_id,
            tool: operation.tool,
            input_json: operation.input.to_string(),
            output: operation.output,
        })
        .collect();
    if let Err(e) = checkpoints
        .save_with_operations(
            jeeves_state::checkpoints::CheckpointWrite {
                turn_id,
                session_id: session,
                user_message,
                messages_json: &messages_json,
                iterations: cp.iterations,
                usage_json: &usage_json,
                run_id: run,
                round_id: Some(&cp.round_id),
                round_no: Some(round_no),
            },
            &operations,
        )
        .await
    {
        eprintln!("(jeeves) checkpoint persistence failed; stopping execution: {e}");
        return Err(format!("checkpoint persistence failed: {e}"));
    }
    Ok(jeeves_state::ledger::digest_of(serde_json::json!({"round":cp.round_id,"iterations":cp.iterations,"messagesDigest":jeeves_state::ledger::digest_of(messages_json.as_bytes()),"usage":usage_json,"operations":operations.iter().map(|op|(&op.tool_use_id,&op.tool,&op.input_json,&op.output)).collect::<Vec<_>>()}).to_string().as_bytes()))
}
