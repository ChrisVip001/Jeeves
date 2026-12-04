//! The memory center's protocol: what the dashboard reads and what the human can trigger.
//!
//! These are **read surfaces plus one human-only action**. The model has no route here:
//! the ledger is append-only, the memory pages belong to the bundle, and compaction is a
//! decision a person makes when they can see the meter. Kept in its own module so `v2.rs`
//! stays the wire's core and this stays the window onto it.

/// One ledger row as the dashboard shows it: kind, a short preview, and whether the full
/// bytes still exist (`exact`) or only a folded summary came through the backfill.
#[crate::wire]
pub struct LedgerEntryView {
    pub kind: String,
    /// First line(s) of the payload, already trimmed for a list row.
    pub preview: String,
    /// `exact` | `folded` — a folded entry is honest about being a summary.
    pub fidelity: String,
    pub bytes: i32,
}

/// One turn in the ledger list: what happened, and how much of it is still recoverable.
#[crate::wire]
pub struct LedgerTurnView {
    pub turn_id: String,
    pub at: String,
    /// One line: the user's first sentence.
    pub preview: String,
    pub entries: i32,
    /// `exact` when every row is exact; `folded` when the backfill touched it.
    pub fidelity: String,
    pub consolidated: bool,
}

#[crate::wire]
pub struct MemoryLedgerParams {
    pub session_id: String,
    /// Newest-first cap. Defaults to 30.
    pub limit: Option<i32>,
    /// Present = also return this turn's entries.
    pub turn_id: Option<String>,
}

#[crate::wire]
pub struct MemoryLedgerResponse {
    pub turns: Vec<LedgerTurnView>,
    /// Empty unless `turnId` was asked for.
    pub entries: Vec<LedgerEntryView>,
}

/// One row of the catalog (`index.md`): enough to choose a page, not enough to replace it.
#[crate::wire]
pub struct MemoryPageSummary {
    pub slug: String,
    pub title: String,
    pub kind: String,
    pub summary: String,
    pub updated: String,
}

#[crate::wire]
pub struct MemoryIndexResponse {
    /// The generated catalog, byte-for-byte the text the prompt carries.
    pub catalog: String,
    pub pages: Vec<MemoryPageSummary>,
}

#[crate::wire]
pub struct MemoryPageParams {
    /// Page slug, no `.md` (`alex`, not `alex.md`).
    pub page: String,
}

#[crate::wire]
pub struct MemoryPageView {
    pub slug: String,
    pub title: String,
    pub kind: String,
    pub summary: String,
    pub body: String,
    /// Provenance: the ledger rows this page was distilled from (`ledger:12345`).
    pub sources: Vec<String>,
    pub updated: String,
}

#[crate::wire]
pub struct MemoryPageResponse {
    /// `None` = no such page (the dashboard shows the path and says so, not an empty page).
    pub page: Option<MemoryPageView>,
}

/// One section of the context: soul, memory, skills, tools, history, summary.
#[crate::wire]
pub struct ContextPart {
    pub name: String,
    pub tokens: i32,
}

/// How the window is spent this turn. `ratio` is `used / budget`, already computed: the
/// frontend must not have to guess which denominator was meant.
#[crate::wire]
pub struct ContextUsage {
    pub used_tokens: i32,
    pub budget_tokens: i32,
    pub ratio: f64,
    pub parts: Vec<ContextPart>,
    /// Set once `ratio` crosses `runtime.context_warn_ratio`: one honest sentence, no dialog.
    pub notice: Option<String>,
}

#[crate::wire]
pub struct ContextUsageParams {
    pub session_id: String,
}

#[crate::wire]
pub struct ContextUsageResponse {
    /// `None` = no turn has run in this session yet.
    pub usage: Option<ContextUsage>,
}

/// One skill's turn count: how often its body actually entered a prompt.
#[crate::wire]
pub struct SkillStat {
    pub name: String,
    pub hits: i32,
    pub last_hit: Option<String>,
}

#[crate::wire]
pub struct SkillStatsResponse {
    pub data: Vec<SkillStat>,
}

#[crate::wire]
pub struct SessionCompactParams {
    pub session_id: String,
    /// What to keep in the summary ("the migration plan"), optional.
    pub focus: Option<String>,
}

#[crate::wire]
pub struct SessionCompactResponse {
    /// How many turns the new summary covers.
    pub covered_turns: i32,
    pub summary_tokens: i32,
}
