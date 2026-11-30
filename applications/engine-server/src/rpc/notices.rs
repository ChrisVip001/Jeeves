//! Best-effort channel notices claimed by a channel adapter.
use super::*;
use jeeves_engine_host::host::EventOutlet;

pub(super) async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    _request_id: &RequestId,
    _sink: &dyn EventOutlet,
) -> Result<Option<Outcome>, ErrorObject> {
    match method {
        methods::CHANNEL_NOTICE_CLAIM => {
            let p: jeeves_protocol::ChannelNoticeClaim = parse(params, method)?;
            respond(
                jeeves_engine_host::workbench::task::notices::claim(
                    &server.engine.pool,
                    &p.account_id,
                )
                .await
                .map_err(internal)?,
            )
        }
        methods::CHANNEL_NOTICE_ACK => {
            let p: jeeves_protocol::ChannelNoticeAck = parse(params, method)?;
            respond(
                jeeves_engine_host::workbench::task::notices::ack(&server.engine.pool, p)
                    .await
                    .map_err(internal)?,
            )
        }
        _ => return Ok(None),
    }
    .map(Some)
}
