//! The handshake: one method negotiates the protocol version and optional features.
use super::*;
use jeeves_engine_host::host::EventOutlet;

pub(crate) const SUPPORTED_FEATURES: &[&str] = &[
    "streaming",
    "images",
    "approval",
    "attachments",
    "tasks",
    "memory",
    "tools",
];

fn negotiate(features: Vec<String>) -> (Vec<String>, Vec<String>) {
    features
        .into_iter()
        .partition(|feature| SUPPORTED_FEATURES.contains(&feature.as_str()))
}

pub(super) async fn route(
    _server: &Server,
    method: &str,
    params: Option<&Value>,
    _request_id: &RequestId,
    _sink: &dyn EventOutlet,
) -> Result<Option<Outcome>, ErrorObject> {
    match method {
        methods::SESSION_CAPABILITIES => {
            let p: SessionCapabilitiesParams = parse(params, method)?;
            if let Some(version) = p.protocol_version {
                jeeves_protocol::check_protocol_version(
                    version,
                    jeeves_protocol::PROTOCOL_VERSION,
                )?;
            }
            let (accepted, unsupported) = negotiate(p.features);
            respond(SessionCapabilitiesResponse {
                protocol_version: jeeves_protocol::PROTOCOL_VERSION,
                accepted,
                unsupported,
            })
        }
        _ => return Ok(None),
    }
    .map(Some)
}

#[cfg(test)]
mod capabilities_tests {
    use super::negotiate;

    #[test]
    fn unknown_features_are_refused_not_silently_ignored() {
        let (accepted, unsupported) = negotiate(vec![
            "streaming".into(),
            "biometrics".into(),
            "images".into(),
        ]);
        assert_eq!(accepted, vec!["streaming", "images"]);
        assert_eq!(unsupported, vec!["biometrics"]);
    }

    #[test]
    fn an_empty_declaration_is_valid() {
        assert_eq!(negotiate(vec![]), (vec![], vec![]));
    }
}
