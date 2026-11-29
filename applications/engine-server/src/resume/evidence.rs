use crate::{EventSink, Server};
use jeeves_provider::Message;
use jeeves_state::CheckpointRow;
use std::collections::BTreeMap;

pub(super) async fn recover_messages(
    server: &Server,
    sink: &EventSink,
    row: &mut CheckpointRow,
) -> Option<Vec<Message>> {
    let result = async {
        let mut receipts = BTreeMap::new();
        if row.run_id.is_none()
            && row.status == "open"
            && row.start_input_json.is_none()
            && let Ok(messages) = serde_json::from_str::<Vec<Message>>(&row.messages_json)
        {
            for (id, (tool, input)) in jeeves_react_runtime::recovery::pending_tools(&messages)
                .map_err(anyhow::Error::msg)?
            {
                if matches!(
                    tool,
                    crate::interaction::task_tool::NAME | "selected_price_watch"
                ) && let Some(receipt) =
                    crate::interaction::handoff::committed_result(server, row, id, input).await?
                {
                    receipts.insert(id.to_string(), receipt);
                }
            }
        }
        jeeves_react_runtime::restore::messages(&server.pool, row, &receipts).await
    }
    .await;
    match result {
        Ok(messages) => Some(messages),
        Err(error) => {
            crate::task::contract::stop_recovery(server, sink, row, &format!("{error:#}")).await;
            None
        }
    }
}
