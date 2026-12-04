//! Memory reads, edits and owner maintenance.
use super::*;
use crate::narrow;

fn count(value: usize) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

fn fact_id(text: &str) -> Result<i64, ErrorObject> {
    text.parse::<i64>()
        .ok()
        .filter(|id| id.to_string() == text)
        .ok_or_else(|| {
            jeeves_protocol::errors::invalid("factId must be a canonical decimal 64-bit row ID")
        })
}

pub(super) async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
) -> Result<Option<Outcome>, ErrorObject> {
    match method {
        methods::MEMORY_SEARCH => {
            let p: MemorySearchParams = parse(params, method)?;
            let top_k = p.top_k.unwrap_or(DEFAULT_TOP_K);
            let facts = server
                .engine
                .facts
                .search(&p.query, top_k)
                .await
                .map_err(internal)?;
            let episodes = server
                .engine
                .episodes
                .search(&p.query, EPISODE_HITS)
                .await
                .map_err(internal)?;
            respond(MemorySearchResponse {
                facts: facts.into_iter().map(to_fact).collect(),
                episodes: episodes.into_iter().map(to_episode).collect(),
            })
        }

        methods::MEMORY_LIST => {
            let p: MemoryListParams = parse(params, method)?;
            let limit = p.limit.unwrap_or(DEFAULT_LIMIT);
            let offset = p
                .cursor
                .as_deref()
                .and_then(|c| c.parse::<u32>().ok())
                .unwrap_or(0);
            let rows = server
                .engine
                .facts
                .recent(limit, offset)
                .await
                .map_err(internal)?;
            let next = (rows.len() as u32 == limit).then(|| (offset + limit).to_string());
            respond(MemoryListResponse {
                data: rows.into_iter().map(to_fact).collect(),
                next_cursor: next,
            })
        }

        methods::MEMORY_LIST_EPISODES => {
            let p: MemoryListEpisodesParams = parse(params, method)?;
            let limit = p.limit.unwrap_or(EPISODE_LIMIT);
            let rows = server
                .engine
                .episodes
                .recent(limit)
                .await
                .map_err(internal)?;
            respond(MemoryListEpisodesResponse {
                data: rows.into_iter().map(to_episode).collect(),
                next_cursor: None,
            })
        }

        methods::MEMORY_VALIDITY => {
            let p: jeeves_protocol::MemoryValidityParams = parse(params, method)?;
            let id = fact_id(&p.fact_id)?;
            let changed = server
                .engine
                .facts
                .set_validity(id, p.valid_from.as_deref(), p.valid_until.as_deref())
                .await
                .map_err(internal)?;
            respond(jeeves_protocol::MemoryValidityResponse { changed })
        }
        methods::MEMORY_PROVENANCE => {
            let p: jeeves_protocol::MemoryProvenanceParams = parse(params, method)?;
            let id = fact_id(&p.fact_id)?;
            let (valid_from, valid_until) =
                server.engine.facts.validity(id).await.map_err(internal)?;
            let observations = server
                .engine
                .facts
                .observations_detailed(id)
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
                    .validity_origin(id)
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
        methods::MEMORY_REBUILD => {
            let facts = &server.engine.facts;
            let bundle = jeeves_memory::bundle::Bundle::for_layer(
                &server.home(),
                server.settings().tenant_memory(),
            );
            let restored = jeeves_memory::mirror::reindex_from_pages(facts, &bundle)
                .await
                .map_err(internal)?;
            let sync = jeeves_memory::mirror::sync_edited_pages(facts, &bundle)
                .await
                .map_err(internal)?;
            let report = jeeves_memory::mirror::mirror_facts(facts, &bundle)
                .await
                .map_err(internal)?;
            respond(jeeves_protocol::MemoryRebuildResponse {
                restored: count(restored),
                updated: count(sync.updated),
                deleted: count(sync.deleted),
                added: count(sync.added),
                written: count(report.written),
                skipped: count(report.skipped),
                orphaned: count(report.orphaned),
                index_path: bundle.root().join("index.md").display().to_string(),
            })
        }
        methods::MEMORY_BACKFILL => {
            let pool = &server.engine.pool;
            let before = jeeves_state::Ledger::new(pool.clone())
                .count()
                .await
                .map_err(internal)?;
            if before > 0 {
                return respond(jeeves_protocol::MemoryBackfillResponse {
                    already_filled: Some(before),
                    ..Default::default()
                })
                .map(Some);
            }
            let report = jeeves_state::ledger::backfill_from_chat(pool)
                .await
                .map_err(internal)?;
            respond(jeeves_protocol::MemoryBackfillResponse {
                already_filled: None,
                sessions: count(report.sessions),
                turns: count(report.turns),
                rows: count(report.rows),
            })
        }
        _ => return Ok(None),
    }
    .map(Some)
}
