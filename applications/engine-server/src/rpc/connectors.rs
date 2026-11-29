//! Capability cards, connector settings and the OAuth start.
use super::*;

pub(super) async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    _request_id: &RequestId,
    _sink: &EventSink,
) -> Result<Option<Outcome>, ErrorObject> {
    match method {
        methods::CONNECTOR_TOOLS | methods::CONNECTOR_TOOLS_SET => {
            let result = if method == methods::CONNECTOR_TOOLS {
                let p: jeeves_protocol::CapabilityProbeParams = parse(params, method)?;
                server.connector_tools(&p.id).await
            } else {
                server.set_connector_tool(parse(params, method)?).await
            };
            respond(result.map_err(|message| ErrorObject {
                code: codes::INVALID_PARAMS,
                message,
                data: None,
            })?)
        }
        methods::CONNECTOR_CATALOG => respond(jeeves_mcp::manifest::catalog()),
        methods::CAPABILITY_LIST => respond(server.capability_list()),

        methods::CONNECTOR_SETTINGS => {
            respond(server.connector_settings().map_err(|message| ErrorObject {
                code: codes::INVALID_PARAMS,
                message,
                data: None,
            })?)
        }

        methods::CONNECTOR_SETTINGS_SAVE => {
            let params: jeeves_protocol::ConnectorSettingsSaveParams = parse(params, method)?;
            respond(
                server
                    .save_connector_settings(params)
                    .await
                    .map_err(|message| ErrorObject {
                        code: codes::INVALID_PARAMS,
                        message,
                        data: None,
                    })?,
            )
        }

        methods::CONNECTOR_OAUTH_START => {
            let p: jeeves_protocol::ConnectorOAuthStartParams = parse(params, method)?;
            respond(
                crate::connector_oauth::start_connector_oauth(
                    &server.host,
                    &server.sessions,
                    &p.id,
                )
                .await
                .map_err(|message| ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message,
                    data: None,
                })?,
            )
        }

        methods::CAPABILITY_PROBE => {
            let p: jeeves_protocol::CapabilityProbeParams = parse(params, method)?;
            match server.capability_probe(&p.id) {
                Ok(r) => respond(r),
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
