//! Human memory edits: validity, provenance, remember and forget.
use super::*;
use jeeves_engine_host::host::EventOutlet;
use jeeves_engine_host::workbench::narrow;

pub(super) async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    _request_id: &RequestId,
    _sink: &dyn EventOutlet,
) -> Result<Option<Outcome>, ErrorObject> {
    match method {
        methods::MEMORY_VALIDITY => {
            let p: jeeves_protocol::MemoryValidityParams = parse(params, method)?;
            let changed = server
                .engine
                .facts
                .set_validity(
                    i64::from(p.fact_id),
                    p.valid_from.as_deref(),
                    p.valid_until.as_deref(),
                )
                .await
                .map_err(internal)?;
            respond(jeeves_protocol::MemoryValidityResponse { changed })
        }
        methods::MEMORY_PROVENANCE => {
            let p: jeeves_protocol::MemoryProvenanceParams = parse(params, method)?;
            let (valid_from, valid_until) = server
                .engine
                .facts
                .validity(i64::from(p.fact_id))
                .await
                .map_err(internal)?;
            let observations = server
                .engine
                .facts
                .observations_detailed(i64::from(p.fact_id))
                .await
                .map_err(internal)?
                .into_iter()
                .map(|(context_digest, refs, observed_at, assessment_json)| {
                    Ok(jeeves_protocol::MemoryObservation {
                        context_digest,
                        source_refs: serde_json::from_str(&refs)?,
                        observed_at,
                        assessment_json,
                    })
                })
                .collect::<anyhow::Result<Vec<_>>>()
                .map_err(internal)?;
            respond(jeeves_protocol::MemoryProvenanceResponse {
                fact_id: p.fact_id,
                valid_from,
                valid_until,
                validity_origin: server
                    .engine
                    .facts
                    .validity_origin(i64::from(p.fact_id))
                    .await
                    .map_err(internal)?,
                observations,
            })
        }
        methods::MEMORY_REMEMBER => {
            let p: MemoryRememberParams = parse(params, method)?;
            let source = p
                .source
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "user".to_string());
            let bundle = jeeves_memory::bundle::Bundle::for_layer(
                &server.home(),
                server.settings().tenant_memory(),
            );
            let change = jeeves_memory::store::Change::Remember {
                subject: &p.subject,
                content: &p.content,
                source: &source,
                kind: "fact",
            };
            let row = match jeeves_memory::store::apply(&server.engine.facts, &bundle, change)
                .await
                .map_err(internal)?
            {
                jeeves_memory::store::Outcome::Remembered { row, .. } => row,
                _ => unreachable!("Remember answers Remembered"),
            };
            respond(MemoryRememberResponse { fact: to_fact(row) })
        }
        methods::MEMORY_FORGET => {
            let p: MemoryForgetParams = parse(params, method)?;
            let bundle = jeeves_memory::bundle::Bundle::for_layer(
                &server.home(),
                server.settings().tenant_memory(),
            );
            let change = jeeves_memory::store::Change::ForgetSubject {
                subject: &p.subject,
            };
            let removed = match jeeves_memory::store::apply(&server.engine.facts, &bundle, change)
                .await
                .map_err(internal)?
            {
                jeeves_memory::store::Outcome::Forgot(removed) => removed,
                _ => unreachable!("ForgetSubject answers Forgot"),
            };
            respond(MemoryForgetResponse {
                removed: narrow(removed as i64),
            })
        }
        _ => return Ok(None),
    }
    .map(Some)
}
