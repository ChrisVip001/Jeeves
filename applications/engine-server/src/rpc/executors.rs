//! Executor controls and task browser sessions.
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
            let p: TaskGetParams = parse(params, method)?;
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
            let p: TaskGetParams = parse(params, method)?;
            respond(server.host.browser.frame(&p.task_id).await?)
        }
        _ => return Ok(None),
    }
    .map(Some)
}
