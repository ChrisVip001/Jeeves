//! Capability cards, connector settings and the OAuth start.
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
        methods::CONNECTOR_TOOLS | methods::CONNECTOR_TOOLS_SET => {
            let result = if method == methods::CONNECTOR_TOOLS {
                let p: jeeves_protocol::CapabilityProbeParams = parse(params, method)?;
                jeeves_engine_host::workbench::connector_tools::connector_tools(&server.host, &p.id)
                    .await
            } else {
                jeeves_engine_host::workbench::connector_tools::set_connector_tool(
                    &server.host,
                    parse(params, method)?,
                )
                .await
            };
            respond(result.map_err(|message| ErrorObject {
                code: codes::INVALID_PARAMS,
                message,
                data: None,
            })?)
        }
        methods::CONNECTOR_CATALOG => respond(jeeves_mcp::manifest::catalog()),
        methods::CAPABILITY_LIST => respond(
            jeeves_engine_host::workbench::capability::capability_list(&server.host),
        ),

        methods::CONNECTOR_SETTINGS => respond(
            jeeves_engine_host::workbench::connector_settings::connector_settings(&server.host)
                .map_err(|message| ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message,
                    data: None,
                })?,
        ),

        methods::CONNECTOR_SETTINGS_SAVE => {
            let params: jeeves_protocol::ConnectorSettingsSaveParams = parse(params, method)?;
            respond(
                jeeves_engine_host::workbench::connector_settings::save_connector_settings(
                    &server.sessions,
                    &server.host,
                    params,
                )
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
                jeeves_engine_host::workbench::connector_oauth::start_connector_oauth(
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
            match jeeves_engine_host::workbench::capability::capability_probe(&server.host, &p.id) {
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
