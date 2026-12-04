//! Conversations: capabilities, permissions, listing, updates and transcript pages.
use super::*;
#[cfg(feature = "assistant")]
use jeeves_assistant::delegation;
#[cfg(feature = "assistant")]
use jeeves_assistant::interaction;
use jeeves_engine_host::host::EventOutlet;
#[cfg(not(feature = "assistant"))]
use jeeves_engine_host::workbench::headless as interaction;
#[cfg(not(feature = "assistant"))]
use jeeves_engine_host::workbench::headless as delegation;

pub(super) async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    _request_id: &RequestId,
    sink: &dyn EventOutlet,
) -> Result<Option<Outcome>, ErrorObject> {
    match method {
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
            let all: Vec<_> = server
                .engine
                .chat
                .sessions()
                .await
                .map_err(internal)?
                .into_iter()
                .filter(|session| session.id == interaction::MAIN_SESSION)
                .collect();
            let data: Vec<_> = all
                .iter()
                .skip(offset)
                .take(limit)
                .cloned()
                .map(to_session)
                .collect();
            let next = (offset + limit < all.len()).then(|| (offset + limit).to_string());
            respond(SessionListResponse {
                data,
                next_cursor: next,
            })
        }
        methods::SESSION_GET => {
            let p: SessionGetParams = parse(params, method)?;
            let row = server
                .engine
                .chat
                .session(&p.session_id)
                .await
                .map_err(internal)?;
            match row {
                Some(row) => respond(SessionGetResponse {
                    session: to_session(row),
                }),
                None => Err(no_such_session(&p.session_id)),
            }
        }
        methods::SESSION_UPDATE => {
            let p: SessionUpdateParams = parse(params, method)?;
            interaction::require_main(Some(&p.session_id))?;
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
            match server
                .engine
                .chat
                .session(&p.session_id)
                .await
                .map_err(internal)?
            {
                Some(row) => respond(SessionUpdateResponse {
                    session: to_session(row),
                }),
                None => Err(no_such_session(&p.session_id)),
            }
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
                jeeves_engine_host::workbench::task::dispatch::active_inputs(server, &p.session_id)
                    .await?
            } else {
                None
            };
            let mut data: Vec<_> = rows.into_iter().filter_map(to_message).collect();
            if task_session {
                for message in &mut data {
                    if message.role == MessageRole::User {
                        message.content =
                            delegation::visible_instruction(&message.content).to_owned();
                    }
                }
            }
            respond(SessionMessagesResponse {
                active_inputs,
                data,
                next_cursor,
            })
        }

        methods::SESSION_MAIN => respond(interaction::main_session(server, sink).await?),
        _ => return Ok(None),
    }
    .map(Some)
}
