//! Edge hosts under `crate::workbench::hosts`: devices, the Mac window, executors and the task browser.
use super::*;

pub(super) async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    _request_id: &RequestId,
    _sink: &EventSink,
) -> Result<Option<Outcome>, ErrorObject> {
    match method {
        methods::DEVICE_PAIR => respond(
            crate::workbench::hosts::devices::pair(&server.sessions.push, parse(params, method)?)
                .await?,
        ),
        methods::DEVICE_REVOKE => respond(
            crate::workbench::hosts::devices::revoke(&server.sessions.push, parse(params, method)?)
                .await?,
        ),
        methods::DEVICE_LIST => {
            respond(crate::workbench::hosts::devices::list(&server.engine.pool).await?)
        }
        methods::DEVICE_REPORT => respond(
            crate::workbench::hosts::devices::report(&server.engine.pool, parse(params, method)?)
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
        methods::EXECUTOR_CONTROL => respond(
            server
                .host
                .browser
                .executor_status()
                .await
                .map_err(internal)?,
        ),
        methods::EXECUTOR_STOP => respond(
            server
                .host
                .browser
                .emergency_stop()
                .await
                .map_err(internal)?,
        ),
        methods::EXECUTOR_RELEASE => {
            let p: jeeves_protocol::ExecutorReleaseParams = parse(params, method)?;
            respond(
                server
                    .host
                    .browser
                    .release(p.expected_generation)
                    .await
                    .map_err(internal)?,
            )
        }
        methods::ENGINE_IDLE => respond(server.idle_snapshot().await.map_err(internal)?),
        methods::ENGINE_PREPARE_DRAIN => {
            let p: jeeves_protocol::PrepareDrainParams = parse(params, method)?;
            respond(server.prepare_drain(p).await.map_err(internal)?)
        }
        methods::BROWSER_LIST => {
            let p: jeeves_protocol::BrowserListParams = parse(params, method)?;
            respond(
                server
                    .host
                    .browser
                    .list(&server.engine.chat, &p.session_id)
                    .await?,
            )
        }
        methods::BROWSER_START => {
            let p: jeeves_protocol::BrowserStartParams = parse(params, method)?;
            respond(server.host.browser.start(&server.engine.tasks, p).await?)
        }
        methods::BROWSER_INPUT => respond(
            server
                .host
                .browser
                .human_input(parse(params, method)?)
                .await
                .map_err(internal)?,
        ),
        methods::BROWSER_DOWNLOADS => {
            let p: jeeves_protocol::TaskGetParams = parse(params, method)?;
            respond(
                server
                    .host
                    .browser
                    .downloads(&p.task_id)
                    .await
                    .map_err(internal)?,
            )
        }
        methods::BROWSER_DOWNLOAD => respond(
            server
                .host
                .browser
                .decide_download(parse(params, method)?)
                .await
                .map_err(internal)?,
        ),
        methods::BROWSER_CONTROL => {
            let p: jeeves_protocol::BrowserControlParams = parse(params, method)?;
            respond(server.host.browser.control(p).await?)
        }
        methods::BROWSER_FRAME => {
            let p: jeeves_protocol::TaskGetParams = parse(params, method)?;
            respond(server.host.browser.frame(&p.task_id).await?)
        }
        _ => return Ok(None),
    }
    .map(Some)
}
