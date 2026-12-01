//! Settings, model profiles, routing tiers, usage and the model catalog.
use super::*;
use jeeves_engine_host::host::EventOutlet;

pub(super) async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    _request_id: &RequestId,
    sink: &dyn EventOutlet,
) -> Result<Option<Outcome>, ErrorObject> {
    match method {
        methods::CONFIG_READ => {
            let _p: ConfigReadParams = parse(params, method)?;
            respond(ConfigReadResponse {
                config: server.settings().view(),
            })
        }

        methods::CONFIG_WRITE => {
            let p: ConfigWriteParams = parse(params, method)?;
            let view = server
                .apply_config_patch(&p.patch)
                .map_err(|message| ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message,
                    data: None,
                })?;
            respond(ConfigWriteResponse { config: view })
        }

        methods::MODEL_PROFILES => {
            if let Some(value) = params
                && value.as_object().is_some_and(|o| !o.is_empty())
            {
                return Err(ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message: format!("{method} takes no parameters"),
                    data: None,
                });
            }
            let _: ModelProfilesParams = ModelProfilesParams;
            respond(jeeves_engine_host::workbench::models::model_profiles(
                &server.host,
            ))
        }

        methods::MODEL_SAVE => {
            let p: ModelSaveParams = parse(params, method)?;
            match jeeves_engine_host::workbench::models::model_save(
                &server.sessions,
                &server.host,
                p,
            ) {
                Ok(response) => {
                    jeeves_engine_host::workbench::task::dispatch::kick(
                        server.clone(),
                        sink.clone_box(),
                    );
                    respond(response)
                }
                Err(message) => Err(ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message,
                    data: None,
                }),
            }
        }

        methods::MODEL_REMOVE => {
            let p: ModelRemoveParams = parse(params, method)?;
            respond(
                jeeves_engine_host::workbench::models::model_remove(
                    &server.sessions,
                    &server.host,
                    p,
                )
                .map_err(internal)?,
            )
        }

        methods::MODEL_ROUTES => {
            if let Some(value) = params
                && value.as_object().is_some_and(|o| !o.is_empty())
            {
                return Err(ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message: format!("{method} takes no parameters"),
                    data: None,
                });
            }
            respond(jeeves_engine_host::workbench::models::model_routes(
                &server.host,
            ))
        }

        methods::MODEL_ROUTES_SAVE => {
            let p: ModelRoutesSaveParams = parse(params, method)?;
            match jeeves_engine_host::workbench::models::model_routes_save(&server.host, p) {
                Ok(response) => respond(response),
                Err(message) => Err(ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message,
                    data: None,
                }),
            }
        }

        methods::USAGE_SUMMARY => {
            let p: UsageSummaryParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::models::usage_summary(&server.engine, p).await)
        }

        methods::MODEL_LIST => {
            let p: ModelListParams = parse(params, method)?;
            let data = server
                .host
                .catalog
                .entries()
                .iter()
                .filter(|info| p.provider.as_deref().is_none_or(|want| info.id == want))
                .map(|info| ModelInfo {
                    id: info.model.clone(),
                    provider: info.id.clone(),
                    label: None,
                    flagship: Some(info.model.clone()),
                    fast: info.small_model.clone(),
                })
                .collect();
            respond(ModelListResponse {
                data,
                next_cursor: None,
            })
        }
        _ => return Ok(None),
    }
    .map(Some)
}
