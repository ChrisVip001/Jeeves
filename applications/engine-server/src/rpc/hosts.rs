//! Edge hosts under `jeeves_engine_host::workbench::hosts`: devices, the Mac window, executors and the task browser.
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
        methods::DEVICE_PAIR => respond(
            jeeves_engine_host::workbench::hosts::devices::pair(
                &server.sessions.push,
                parse(params, method)?,
            )
            .await?,
        ),
        methods::DEVICE_REVOKE => respond(
            jeeves_engine_host::workbench::hosts::devices::revoke(
                &server.sessions.push,
                parse(params, method)?,
            )
            .await?,
        ),
        methods::DEVICE_LIST => {
            respond(jeeves_engine_host::workbench::hosts::devices::list(&server.engine.pool).await?)
        }
        methods::DEVICE_REPORT => respond(
            jeeves_engine_host::workbench::hosts::devices::report(
                &server.engine.pool,
                parse(params, method)?,
            )
            .await?,
        ),
        methods::DESKTOP_STATUS => respond(
            server
                .desktop_status(parse(params, method)?)
                .await
                .map_err(internal)?,
        ),
        methods::DESKTOP_SELECT => respond(
            server
                .desktop_select(parse(params, method)?)
                .await
                .map_err(internal)?,
        ),
        methods::DESKTOP_OBSERVE => respond(
            server
                .desktop_observe(parse(params, method)?)
                .await
                .map_err(internal)?,
        ),
        methods::DESKTOP_ACT => respond(
            server
                .desktop_act(parse(params, method)?)
                .await
                .map_err(internal)?,
        ),
        methods::DESKTOP_TAKEOVER => respond(
            server
                .desktop_takeover(parse(params, method)?)
                .await
                .map_err(internal)?,
        ),
        methods::DESKTOP_MODEL => respond(
            server
                .desktop_model(parse(params, method)?)
                .await
                .map_err(internal)?,
        ),
        methods::DESKTOP_FRAME => respond(
            server
                .desktop_frame(parse(params, method)?)
                .await
                .map_err(internal)?,
        ),
        methods::DESKTOP_SHARE => respond(
            server
                .desktop_share(parse(params, method)?)
                .await
                .map_err(internal)?,
        ),
        _ => return Ok(None),
    }
    .map(Some)
}
