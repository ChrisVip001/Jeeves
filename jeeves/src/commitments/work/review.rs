//! Read-only projections over one owner snapshot. No extra clock, account
//! writes, model calls or file access while preparing these suggestions.
use super::{Finding, Outcome, Status};
use crate::commitments::Overview;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feedback {
    Missed,
    Unnecessary,
}

#[derive(Serialize)]
pub struct Conflict {
    pub ids: Vec<String>,
    pub at: i64,
}

#[derive(Default, Serialize)]
pub struct Metrics {
    pub checks: usize,
    pub notices: usize,
    pub late: usize,
    pub overdue: usize,
    pub missed: usize,
    pub unnecessary: usize,
    pub unavailable: usize,
    pub unknown: usize,
    pub merged: u64,
}

impl Overview {
    /// A shared time alone is insufficient. Match the same authorized file,
    /// or identical reminder text for items without a file. The owner can
    /// dismiss one occurrence without automatically changing either plan.
    pub fn conflicts(&self) -> Vec<Conflict> {
        if self
            .preferences
            .get("follow/conflicts")
            .and_then(|p| p.value.as_deref())
            == Some("off")
        {
            return vec![];
        }
        let mut groups = BTreeMap::new();
        for (id, work) in &self.work {
            let Some(item) = self.commitments.get(id) else {
                continue;
            };
            let Some(at) = item.next_check else { continue };
            if item.status != Status::Waiting || work.dismissed_due == Some(item.due_at) {
                continue;
            }
            let (workspace, text) = match &work.source {
                Some(source) => (Some(&source.workspace), &source.path),
                None => (
                    None,
                    item.skill(&self.skills)
                        .map_or(&work.goal.text, |s| &s.message),
                ),
            };
            groups
                .entry((at, workspace, text))
                .or_insert_with(Vec::new)
                .push(id.clone());
        }
        groups
            .into_iter()
            .filter(|(_, ids)| ids.len() > 1)
            .map(|((at, _, _), ids)| Conflict { ids, at })
            .collect()
    }

    /// Keep owner feedback distinct from observed failures and delays.
    /// "Late" compares to the nominal time, including policy deferrals.
    pub fn metrics(&self, now: i64) -> Metrics {
        let mut totals = Metrics::default();
        for (id, work) in &self.work {
            if self.commitments.get(id).is_some_and(|item| {
                item.status == Status::Waiting
                    && item.due_at < now
                    && self
                        .policy
                        .next_wake(item.due_at, now)
                        .is_ok_and(|due| due <= now)
            }) {
                totals.overdue += 1;
            }
            totals.unknown += usize::from(
                work.result
                    .as_ref()
                    .is_some_and(|r| r.outcome == Outcome::Unknown),
            );
            for check in &work.checks {
                totals.checks += 1;
                totals.notices += usize::from(check.notice.is_some());
                totals.late += usize::from(check.at > check.due_at);
                totals.unavailable += usize::from(check.finding == Finding::Unavailable);
                totals.merged = totals.merged.saturating_add(check.merged);
                match check.feedback {
                    Some(Feedback::Missed) => totals.missed += 1,
                    Some(Feedback::Unnecessary) => totals.unnecessary += 1,
                    None => {}
                }
            }
        }
        totals
    }
}
