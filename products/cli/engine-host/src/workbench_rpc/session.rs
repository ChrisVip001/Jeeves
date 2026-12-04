//! Conversations: capabilities, permissions, listing, updates and transcript pages.
use super::*;

const SUPPORTED_FEATURES: &[&str] = &[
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

async fn session_summary(
    server: &Server,
    id: &str,
) -> Result<jeeves_protocol::SessionSummary, ErrorObject> {
    server
        .engine
        .chat
        .session(id)
        .await
        .map_err(internal)?
        .map(to_session)
        .ok_or_else(|| no_such_session(id))
}

pub(super) async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    sink: &dyn EventOutlet,
    extension: &dyn ConversationExtension,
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
        methods::SESSION_PERMISSION_GET => {
            let p: jeeves_protocol::SessionPermissionGetParams = parse(params, method)?;
            respond(server.permission_view(&p.session_id).await?)
        }
        methods::SESSION_PERMISSION_SET => {
            let p: jeeves_protocol::SessionPermissionSetParams = parse(params, method)?;
            respond(server.set_permission(p, sink).await?)
        }
        methods::SESSION_LIST => {
            let p: SessionListParams = parse(params, method)?;
            let limit = p.limit.unwrap_or(DEFAULT_LIMIT) as usize;
            let offset = p
                .cursor
                .as_deref()
                .and_then(|c| c.parse::<usize>().ok())
                .unwrap_or(0);
            let main = server
                .engine
                .chat
                .session(extension.main_session_id())
                .await
                .map_err(internal)?;
            let next = (offset == 0 && limit == 0 && main.is_some()).then(|| "0".into());
            let data = main
                .into_iter()
                .skip(offset)
                .take(limit)
                .map(to_session)
                .collect();
            respond(SessionListResponse {
                data,
                next_cursor: next,
            })
        }
        methods::SESSION_GET => {
            let p: SessionGetParams = parse(params, method)?;
            respond(SessionGetResponse {
                session: session_summary(server, &p.session_id).await?,
            })
        }
        methods::SESSION_UPDATE => {
            let p: SessionUpdateParams = parse(params, method)?;
            extension.require_main(Some(&p.session_id))?;
            let cwd = match p.cwd.as_deref() {
                None => None,
                Some(text) if text.trim().is_empty() => Some(String::new()),
                Some(text) => checked_cwd(Some(text))?,
            };
            server
                .engine
                .chat
                .update_session(&p.session_id, p.title.as_deref(), cwd.as_deref())
                .await
                .map_err(internal)?;
            respond(SessionUpdateResponse {
                session: session_summary(server, &p.session_id).await?,
            })
        }
        methods::SESSION_MESSAGES => {
            let p: SessionMessagesParams = parse(params, method)?;
            let limit = p.limit.unwrap_or(DEFAULT_LIMIT);
            let before = p.cursor.as_deref().and_then(|c| c.parse::<i64>().ok());
            let task_session = p.session_id.starts_with("task-work:")
                && jeeves_state::dispatch::session_has_dispatch(&server.engine.pool, &p.session_id)
                    .await
                    .map_err(internal)?;
            let _snapshot = if task_session && p.cursor.is_none() {
                Some(server.session_write_lock(&p.session_id).lock_owned().await)
            } else {
                None
            };
            let rows = server
                .engine
                .chat
                .messages(&p.session_id, before, limit)
                .await
                .map_err(internal)?;
            let next_cursor = (rows.len() as u32 == limit)
                .then(|| rows.last().map(|row| row.id.to_string()))
                .flatten();
            let active_inputs = if task_session && p.cursor.is_none() {
                crate::task::dispatch::active_inputs(server, &p.session_id).await?
            } else {
                None
            };
            let mut data: Vec<_> = rows.into_iter().filter_map(to_message).collect();
            if task_session {
                for message in &mut data {
                    if message.role == MessageRole::User {
                        message.content =
                            extension.visible_instruction(&message.content).to_owned();
                    }
                }
            }
            respond(SessionMessagesResponse {
                active_inputs,
                data,
                next_cursor,
            })
        }

        methods::SESSION_MAIN => respond(extension.main_session(server, sink).await?),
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
