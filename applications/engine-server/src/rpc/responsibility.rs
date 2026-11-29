//! Reviewed recurring responsibilities and the legacy schedule jobs.
use super::*;

pub(super) async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    _request_id: &RequestId,
    _sink: &EventSink,
) -> Result<Option<Outcome>, ErrorObject> {
    match method {
        methods::RESPONSIBILITY_REPORTS => {
            let p: jeeves_protocol::ResponsibilityReportsParams = parse(params, method)?;
            respond(
                crate::responsibility::worker::reports(server, &p.id)
                    .await
                    .map_err(internal)?,
            )
        }
        methods::RESPONSIBILITY_PREPARE => respond(crate::responsibility::prepare(
            parse(params, method)?,
            chrono::Utc::now(),
        )?),
        methods::RESPONSIBILITY_REVIEWS => {
            respond(crate::responsibility::reviews::list(server).await?)
        }
        methods::RESPONSIBILITY_EVENT => respond(
            crate::responsibility::events::admit(
                server,
                parse(params, method)?,
                chrono::Utc::now(),
            )
            .await?,
        ),
        methods::RESPONSIBILITY_DECIDE => {
            respond(crate::responsibility::reviews::decide(server, parse(params, method)?).await?)
        }
        methods::RESPONSIBILITY_SAMPLE => respond(
            crate::responsibility::sample(server, parse(params, method)?, chrono::Utc::now())
                .await?,
        ),
        methods::RESPONSIBILITY_AMEND => respond(
            crate::responsibility::amend(server, parse(params, method)?, chrono::Utc::now())
                .await?,
        ),
        methods::RESPONSIBILITY_REGISTER => respond(
            crate::responsibility::register(server, parse(params, method)?, chrono::Utc::now())
                .await?,
        ),
        methods::RESPONSIBILITY_SET_PAUSED => respond(
            crate::responsibility::set_paused(server, parse(params, method)?, chrono::Utc::now())
                .await?,
        ),
        methods::RESPONSIBILITY_LIST => {
            if params
                .is_some_and(|p| !(p.is_null() || p.as_object().is_some_and(|obj| obj.is_empty())))
            {
                return Err(ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message: format!("{method} takes no parameters"),
                    data: None,
                });
            }
            respond(crate::responsibility::list(server, chrono::Utc::now()).await?)
        }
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
            respond(crate::models::schedule_list(&server.engine, &server.host).await)
        }

        methods::SCHEDULE_SAVE => {
            let p: ScheduleSaveParams = parse(params, method)?;
            match crate::models::schedule_save(&server.engine, &server.host, p).await {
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
            match crate::models::schedule_remove(&server.engine, &server.host, p).await {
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
