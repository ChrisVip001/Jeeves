//! Memory-center read views and the single human-triggered compaction.
//!
//! Everything here is a window over state owned elsewhere: the ledger stays append-only, the
//! page bundle belongs to `jeeves-memory`, and context usage is whatever the last turn measured.

use jeeves_protocol::{
    ContextUsage, ContextUsageParams, ContextUsageResponse, ErrorObject, LedgerEntryView,
    LedgerTurnView, MemoryIndexResponse, MemoryLedgerParams, MemoryLedgerResponse,
    MemoryPageParams, MemoryPageResponse, MemoryPageSummary, MemoryPageView, SessionCompactParams,
    SessionCompactResponse, SkillStat, SkillStatsResponse, codes, methods,
};
use serde_json::Value;

const MANUAL_KEEP_TURNS: usize = 2;
const LEDGER_DEFAULT_LIMIT: i32 = 30;

/// The state a read-only memory view may touch.
pub trait MemoryCenterHost {
    fn tenant_memory(&self) -> bool;
    fn home(&self) -> std::path::PathBuf;
    fn ledger(&self) -> &jeeves_state::Ledger;
    fn context_usage(&self, session_id: &str) -> Option<ContextUsage>;
}

/// Compaction additionally needs the active model and a host-owned request meter.
pub trait CompactHost: MemoryCenterHost {
    fn chat(&self) -> &jeeves_state::Chat;
    fn runs(&self) -> &jeeves_state::Runs;
    fn resolved(&self) -> Option<jeeves_model::Resolved>;
    fn active_turn_ids(&self, session_id: &str) -> Vec<String>;
    fn meter(
        &self,
        resolved: &jeeves_model::Resolved,
        session_id: &str,
        turn: &str,
        run: Option<&str>,
    ) -> jeeves_model::Resolved;
    fn new_turn_id(&self) -> String;
}

pub async fn handle<H: CompactHost>(
    host: &H,
    method: &str,
    params: Option<&Value>,
) -> Option<Result<Value, ErrorObject>> {
    let outcome = match method {
        methods::MEMORY_LEDGER => ledger(host, params).await,
        methods::MEMORY_INDEX => index(host),
        methods::MEMORY_PAGE => page(host, params),
        methods::CONTEXT_USAGE => context(host, params),
        methods::SKILL_STATS => skill_stats(host),
        methods::SESSION_COMPACT => compact(host, params).await,
        _ => return None,
    };
    Some(outcome)
}

async fn ledger<H: MemoryCenterHost>(
    host: &H,
    params: Option<&Value>,
) -> Result<Value, ErrorObject> {
    let p: MemoryLedgerParams = parse(params, methods::MEMORY_LEDGER)?;
    let limit = p.limit.unwrap_or(LEDGER_DEFAULT_LIMIT).clamp(1, 200) as u32;
    let turns = host
        .ledger()
        .turns(&p.session_id, limit)
        .await
        .map_err(internal)?;
    let entries = match p.turn_id.as_deref() {
        Some(turn_id) => host
            .ledger()
            .entries(&p.session_id, turn_id)
            .await
            .map_err(internal)?,
        None => Vec::new(),
    };
    encode(MemoryLedgerResponse {
        turns: turns
            .into_iter()
            .map(|row| LedgerTurnView {
                turn_id: row.turn_id,
                at: row.at,
                preview: row.preview,
                entries: narrow(row.events),
                fidelity: row.fidelity,
                consolidated: row.consolidated,
            })
            .collect(),
        entries: entries
            .into_iter()
            .map(|row| LedgerEntryView {
                kind: row.kind.clone(),
                preview: if row.kind == "provider_item" {
                    "Model continuation data".into()
                } else {
                    preview_of(&row.payload)
                },
                fidelity: row.fidelity,
                bytes: narrow(row.payload.len() as i64),
            })
            .collect(),
    })
}

pub fn preview_of(payload: &str) -> String {
    let preview = serde_json::from_str::<Value>(payload)
        .ok()
        .and_then(|value| {
            ["preview", "text", "content", "name", "query"]
                .iter()
                .find_map(|key| value.get(*key).and_then(Value::as_str).map(str::to_string))
        })
        .unwrap_or_else(|| payload.to_string());
    let first_line = preview.lines().next().unwrap_or_default().trim();
    first_line.chars().take(160).collect()
}

fn index<H: MemoryCenterHost>(host: &H) -> Result<Value, ErrorObject> {
    let bundle = crate::bundle::Bundle::for_layer(&host.home(), host.tenant_memory());
    let pages = bundle.pages().map_err(|e| {
        failure(format!(
            "the memory library could not be read ({}): {e}",
            bundle.root().display()
        ))
    })?;
    let catalog = bundle.index_text().map_err(internal)?;
    encode(MemoryIndexResponse {
        catalog,
        pages: pages
            .into_iter()
            .map(|page| MemoryPageSummary {
                slug: page.slug.clone(),
                title: page.title.clone(),
                kind: page.kind.clone(),
                summary: page.summary.clone(),
                updated: page.updated.clone(),
            })
            .collect(),
    })
}

fn page<H: MemoryCenterHost>(host: &H, params: Option<&Value>) -> Result<Value, ErrorObject> {
    let p: MemoryPageParams = parse(params, methods::MEMORY_PAGE)?;
    let bundle = crate::bundle::Bundle::for_layer(&host.home(), host.tenant_memory());
    let found = bundle.read(&p.page).map_err(|e| {
        failure(format!(
            "could not read the memory page ({}): {e}",
            bundle.root().display()
        ))
    })?;
    encode(MemoryPageResponse {
        page: found.map(|page| MemoryPageView {
            slug: page.slug,
            title: page.title,
            kind: page.kind,
            summary: page.summary,
            body: page.body,
            sources: page.sources,
            updated: page.updated,
        }),
    })
}

fn context<H: MemoryCenterHost>(host: &H, params: Option<&Value>) -> Result<Value, ErrorObject> {
    let p: ContextUsageParams = parse(params, methods::CONTEXT_USAGE)?;
    encode(ContextUsageResponse {
        usage: host.context_usage(&p.session_id),
    })
}

fn skill_stats<H: MemoryCenterHost>(host: &H) -> Result<Value, ErrorObject> {
    let path = host.home().join("skill-hits.jsonl");
    let raw = match std::fs::read_to_string(&path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(internal(format!("Could not read the skill usage log: {e}"))),
    };
    let mut ordered: Vec<SkillStat> = Vec::new();
    for line in raw.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(name) = value.get("name").and_then(Value::as_str) else {
            continue;
        };
        let at = value.get("at").and_then(Value::as_str).map(str::to_string);
        match ordered.iter_mut().find(|stat| stat.name == name) {
            Some(stat) => {
                stat.hits += 1;
                stat.last_hit = at;
            }
            None => ordered.push(SkillStat {
                name: name.to_string(),
                hits: 1,
                last_hit: at,
            }),
        }
    }
    ordered.sort_by(|a, b| b.hits.cmp(&a.hits).then_with(|| a.name.cmp(&b.name)));
    encode(SkillStatsResponse { data: ordered })
}

async fn compact<H: CompactHost>(host: &H, params: Option<&Value>) -> Result<Value, ErrorObject> {
    let p: SessionCompactParams = parse(params, methods::SESSION_COMPACT)?;
    let response = compact_session(host, &p.session_id, p.focus.as_deref()).await?;
    encode(response)
}

pub async fn compact_session<H: CompactHost>(
    host: &H,
    session_id: &str,
    focus: Option<&str>,
) -> Result<SessionCompactResponse, ErrorObject> {
    let p = SessionCompactParams {
        session_id: session_id.to_string(),
        focus: focus.map(str::to_string),
    };
    let pairs = host
        .chat()
        .session_history(&p.session_id)
        .await
        .map_err(internal)?;
    let previous = host
        .chat()
        .load_rollup(&p.session_id)
        .await
        .map_err(internal)?;
    let covered = previous.as_ref().map(|(covered, _)| *covered).unwrap_or(0);
    let fresh = crate::compaction::newly_evicted(&pairs, MANUAL_KEEP_TURNS, covered);
    if fresh.is_empty() {
        return Ok(SessionCompactResponse {
            covered_turns: covered,
            summary_tokens: previous
                .as_ref()
                .map(|(_, summary)| narrow(jeeves_model::tokens::estimate_text(summary) as i64))
                .unwrap_or(0),
        });
    }
    let Some(resolved) = host.resolved() else {
        return Err(failure(
            "Compaction costs one model call, but no model is configured yet (model/save first, or set JEEVES_PROVIDER)".to_string(),
        ));
    };
    let owner = host.active_turn_ids(&p.session_id).into_iter().next();
    let turn = owner.unwrap_or_else(|| host.new_turn_id());
    let run = host.runs().for_turn(&turn).await.map_err(internal)?;
    let resolved = host.meter(
        &resolved,
        &p.session_id,
        &turn,
        run.as_ref().map(|r| r.id.as_str()),
    );
    let (covered_now, summary) = crate::compaction::roll_forward_with(
        resolved.client.as_ref(),
        &resolved.model,
        previous,
        &fresh,
        p.focus.as_deref(),
    )
    .await;
    match host
        .chat()
        .save_rollup(&p.session_id, covered_now, &summary)
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            let why = format!(
                "The compaction was not stored: the database already holds a summary covering more turns (concurrent compaction); it covers {covered} turns"
            );
            return Err(failure(why));
        }
        Err(e) => return Err(internal(format!("could not store the summary: {e}"))),
    }
    Ok(SessionCompactResponse {
        covered_turns: covered_now,
        summary_tokens: narrow(jeeves_model::tokens::estimate_text(&summary) as i64),
    })
}

use jeeves_protocol::parse_params as parse;

fn encode<T: serde::Serialize>(value: T) -> Result<Value, ErrorObject> {
    serde_json::to_value(value).map_err(internal)
}

fn narrow(value: i64) -> i32 {
    value.clamp(0, i32::MAX as i64) as i32
}

use jeeves_protocol::errors::internal;

fn failure(message: String) -> ErrorObject {
    ErrorObject::new(codes::INTERNAL_ERROR, message)
}

#[cfg(test)]
mod tests {
    use super::preview_of;

    #[test]
    fn a_ledger_preview_uses_the_payloads_own_text() {
        assert_eq!(
            preview_of("{\"text\":\"first line\\nsecond line\"}"),
            "first line"
        );
        assert_eq!(
            preview_of("{\"preview\":\"ptr → spill/…\",\"bytes\":12}"),
            "ptr → spill/…"
        );
        assert_eq!(preview_of("{\"kind\":\"image\"}"), "{\"kind\":\"image\"}");
        assert_eq!(
            preview_of("one line of plain text"),
            "one line of plain text"
        );
    }

    #[test]
    fn a_long_preview_is_clipped_not_squeezed() {
        let long = "char".repeat(400);
        let clipped = preview_of(&format!("{{\"text\":\"{long}\"}}"));
        assert_eq!(clipped.chars().count(), 160);
    }
}
