//! Owner maintenance that used to open state.db from the CLI: rebuilding the memory library,
//! the one-time ledger backfill, and reviewing scheduled slots. Routed here so the Runtime that
//! holds the execution lock does the writing, and a CLI only asks.
use super::*;
use jeeves_engine_host::host::EventOutlet;

fn count(value: usize) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

pub(super) async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    _request_id: &RequestId,
    _sink: &dyn EventOutlet,
) -> Result<Option<Outcome>, ErrorObject> {
    match method {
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
        methods::SCHEDULE_ACKNOWLEDGE => {
            let p: jeeves_protocol::ScheduleNameParams = parse(params, method)?;
            let acknowledged = crate::acknowledge_schedule(server, &p.name)
                .await
                .map_err(internal)?;
            respond(jeeves_protocol::ScheduleAcknowledgeResponse { acknowledged })
        }
        methods::SCHEDULE_HISTORY => {
            let p: jeeves_protocol::ScheduleNameParams = parse(params, method)?;
            let rows = jeeves_state::schedule_completions::history(
                &server.home().join("state.db"),
                &p.name,
            )
            .await
            .map_err(internal)?;
            respond(jeeves_protocol::ScheduleHistoryResponse {
                entries: rows
                    .into_iter()
                    .map(|row| jeeves_protocol::ScheduleHistoryEntry {
                        kind: row.kind,
                        occurrence: row.occurrence,
                        status: row.status,
                        detail: row.detail,
                        duplicates: row.duplicates,
                    })
                    .collect(),
            })
        }
        _ => return Ok(None),
    }
    .map(Some)
}
