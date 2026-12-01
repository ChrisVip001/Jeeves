//! Turns: start, interrupt, steer, follow-up and the operations ledger.
use super::*;
#[cfg(feature = "assistant")]
use jeeves_assistant::interaction;
use jeeves_engine_host::host::EventOutlet;
#[cfg(not(feature = "assistant"))]
use jeeves_engine_host::workbench::headless as interaction;

pub(super) async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    request_id: &RequestId,
    sink: &dyn EventOutlet,
) -> Result<Option<Outcome>, ErrorObject> {
    match method {
        methods::TURN_OPERATIONS => {
            let params: jeeves_protocol::TurnOperationsParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::turn::operations::inspect(server, &params).await?)
        }
        methods::TURN_RECONCILE => {
            let params: jeeves_protocol::TurnReconcileParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::turn::operations::reconcile(server, params).await?)
        }
        methods::TURN_LIST => {
            let p: TurnListParams = parse(params, method)?;
            let turns = server
                .active_turns(p.session_id.as_deref())
                .into_iter()
                .map(|(turn_id, session_id, started_at)| TurnView {
                    turn_id,
                    session_id,
                    started_at,
                })
                .collect();
            respond(TurnListResponse { turns })
        }

        methods::INTERACTION_START => {
            let p: jeeves_protocol::InteractionStartParams = parse(params, method)?;
            interaction::start(server, p, request_id.clone(), sink).await?;
            Ok(Outcome::SelfSent)
        }
        methods::TURN_START => {
            let p: TurnStartParams = parse(params, method)?;
            interaction::submit_main(server, p, request_id.clone(), sink).await?;
            Ok(Outcome::SelfSent)
        }

        methods::TURN_INTERRUPT => {
            let p: TurnInterruptParams = parse(params, method)?;
            let interrupted = server.interrupt_turn(&p.turn_id);
            respond(TurnInterruptResponse { interrupted })
        }

        methods::TURN_STEER => {
            let p: TurnSteerParams = parse(params, method)?;
            let message = p.message.trim();
            if message.is_empty() {
                return Err(ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message: "The follow-up is empty — an empty message should not cost a turn its next model call."
                        .to_string(),
                    data: None,
                });
            }
            let session_id = interaction::require_main(Some(&p.session_id))?.to_string();
            match server.steer(&session_id, message) {
                Ok((turn_id, queued)) => {
                    sink.notification(ServerNotification::TurnSteered(TurnSteeredNotification {
                        turn_id: turn_id.clone(),
                        session_id,
                        message: message.to_string(),
                        ts: chrono::Local::now().to_rfc3339(),
                    }));
                    respond(TurnSteerResponse { turn_id, queued })
                }
                Err(()) => Err(ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message: format!(
                        "Session {session_id} has no turn running — just call turn/start, no steer needed."
                    ),
                    data: None,
                }),
            }
        }

        methods::TURN_FOLLOW_UP => {
            let p: TurnFollowUpParams = parse(params, method)?;
            let message = p.message.trim();
            if message.is_empty() {
                return Err(ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message:
                        "The message to queue is empty — an empty message should not cost a turn."
                            .to_string(),
                    data: None,
                });
            }
            let session_id = interaction::require_main(Some(&p.session_id))?.to_string();
            match server.follow_up(&session_id, message).await {
                jeeves_engine_host::workbench::FollowUp::Queued(queued) => {
                    respond(TurnFollowUpResponse { session_id, queued })
                }
                jeeves_engine_host::workbench::FollowUp::Idle => Err(ErrorObject {
                    code: codes::INVALID_PARAMS,
                    message: format!(
                        "Session {session_id} has no turn running — \"after this turn\" has nothing to wait for; just call turn/start."
                    ),
                    data: None,
                }),
                jeeves_engine_host::workbench::FollowUp::Failed(why) => Err(ErrorObject {
                    code: codes::INTERNAL_ERROR,
                    message: format!("the queue entry was not written to the database: {why}"),
                    data: None,
                }),
            }
        }
        _ => return Ok(None),
    }
    .map(Some)
}
