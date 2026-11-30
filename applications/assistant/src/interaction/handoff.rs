//! One commit binds the original request, source and executable work before any worker is woken.
use jeeves_protocol::InteractionStartParams;
use sqlx::SqliteConnection;

pub struct Assignment<'a> {
    pub document: Option<crate::task_document::Input>,
    pub request: &'a InteractionStartParams,
    pub instruction: &'a str,
    pub invocation: Option<&'a str>,
    pub context: &'a str,
    pub message: String,
}

impl Assignment<'_> {
    pub async fn commit(&self, conn: &mut SqliteConnection, id: &str) -> anyhow::Result<()> {
        let p = self.request;
        let operation = operation_id(conn, p, self.invocation).await?;
        let evidence = if p.source.is_none() {
            jeeves_state::interactions::recent_evidence(
                conn,
                &p.session_id,
                jeeves_protocol::CHANNEL_TURN_PREFIX,
            )
            .await?
        } else {
            Vec::new()
        };
        let evidence_json = serde_json::to_string(&evidence)?;
        jeeves_state::interactions::insert_handoff(
            conn,
            id,
            &p.session_id,
            &jeeves_state::interactions::Handoff {
                message: &p.message_id,
                instruction: self.instruction,
                context: self.context,
                evidence_json: &evidence_json,
                operation: operation.as_deref(),
            },
        )
        .await?;
        if let Some(origin) = &p.source {
            jeeves_state::task_sources::insert(
                conn,
                id,
                &jeeves_state::task_sources::TaskSource {
                    channel: origin.channel.clone(),
                    account_id: origin.account_id.clone(),
                    chat_id: origin.chat_id.clone(),
                    message_id: origin.message_id.clone(),
                    sender_id: origin.sender_id.clone(),
                },
            )
            .await?;
        }
        if let Some(document) = &self.document {
            return document
                .admit(conn, id, &p.session_id, self.instruction)
                .await;
        }
        let attachments = serde_json::to_string(&p.attachments.as_deref().unwrap_or_default())?;
        jeeves_state::dispatch::TaskDispatch::enqueue_on(
            conn,
            id,
            &self.message,
            &attachments,
            Some(&p.message_id),
        )
        .await?;
        Ok(())
    }
}

pub(super) async fn operation_id(
    conn: &mut SqliteConnection,
    p: &InteractionStartParams,
    invocation: Option<&str>,
) -> sqlx::Result<Option<String>> {
    jeeves_state::interactions::operation_id(
        conn,
        &p.session_id,
        &jeeves_protocol::interaction_turn_id(&p.message_id, p.source.is_some()),
        invocation,
    )
    .await
}

/// The database commit proves local dispatch even if the process lost the tool reply.
pub async fn committed_result(
    server: &crate::workbench::Server,
    row: &jeeves_state::CheckpointRow,
    call: &str,
    input: &serde_json::Value,
) -> anyhow::Result<Option<String>> {
    let op = jeeves_state::interactions::intent_operation(
        &server.engine.pool,
        &row.turn_id,
        row.round_id.as_deref(),
        call,
        &row.session_id,
        &input.to_string(),
    )
    .await?;
    let Some(op) = op else { return Ok(None) };
    match input["action"].as_str() {
        Some("create") => {
            let Some(items) = input["items"].as_array() else {
                return Ok(None);
            };
            let rows = jeeves_state::interactions::handoffs_for_operation(&server.engine.pool, &op)
                .await?;
            let complete = !rows.is_empty()
                && items.len() == rows.len()
                && items.iter().zip(&rows).all(|(item, (_, instruction))| {
                    item["instruction"].as_str() == Some(instruction.as_str())
                });
            if !complete {
                return Ok(None);
            }
            let ids: Vec<_> = rows.into_iter().map(|(id, _)| id).collect();
            Ok(Some(format!("Committed task handoff: {}", ids.join(", "))))
        }
        Some("amend_price") => Ok(jeeves_state::interactions::amendment_for_operation(
            &server.engine.pool,
            &op,
        )
        .await?),
        _ => Ok(None),
    }
}

impl jeeves_engine_host::workbench::task::HandoffCommit for Assignment<'_> {
    fn instruction(&self) -> &str {
        self.instruction
    }

    fn commit<'a>(
        &'a self,
        conn: &'a mut SqliteConnection,
        id: &'a str,
    ) -> jeeves_engine_host::extension::BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(Assignment::commit(self, conn, id))
    }
}
