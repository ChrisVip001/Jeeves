//! Reviewed recurring responsibilities and the legacy schedule jobs.
use super::*;
use jeeves_assistant::DefaultAssistant;
use jeeves_engine_host::extension::BackgroundExtension;
use jeeves_engine_host::host::EventOutlet;

pub(super) async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    _request_id: &RequestId,
    _sink: &dyn EventOutlet,
) -> Result<Option<Outcome>, ErrorObject> {
    if let Some(result) = DefaultAssistant
        .responsibility(server, method, params)
        .await?
    {
        return Ok(Some(Outcome::Value(result)));
    }
    match method {
        methods::SCHEDULE_LIST => {
            if let Some(value) = params
                && value.as_object().is_some_and(|o| !o.is_empty())
            {
                return Err(ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message: format!("{method} takes no parameters"),
                    data: None,
                });
            }
            let _: ScheduleListParams = ScheduleListParams;
            respond(
                jeeves_engine_host::workbench::models::schedule_list(&server.engine, &server.host)
                    .await,
            )
        }

        methods::SCHEDULE_SAVE => {
            let p: ScheduleSaveParams = parse(params, method)?;
            match jeeves_engine_host::workbench::models::schedule_save(
                &server.engine,
                &server.host,
                p,
            )
            .await
            {
                Ok(response) => respond(response),
                Err(message) => Err(ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message,
                    data: None,
                }),
            }
        }

        methods::SCHEDULE_REMOVE => {
            let p: ScheduleRemoveParams = parse(params, method)?;
            match jeeves_engine_host::workbench::models::schedule_remove(
                &server.engine,
                &server.host,
                p,
            )
            .await
            {
                Ok(response) => respond(response),
                Err(message) => Err(ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message,
                    data: None,
                }),
            }
        }
        _ => return Ok(None),
    }
    .map(Some)
}
