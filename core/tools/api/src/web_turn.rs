//! Per-turn web state carried on [`ToolCtx`](crate::ToolCtx): the search budget and the
//! invocation-local receipt slot the registry installs for observed web calls.
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use jeeves_kernel::evidence::WebReceipt;
use tokio::sync::OnceCell;

type SearchKey = (String, u32);
type SearchResult = Arc<OnceCell<String>>;

/// Ignore duplicate ASCII separators in plain search keys, not in quoted or escaped searches.
fn search_query_key(query: &str) -> String {
    if query.contains("  ") && !query.contains(['"', '\'', '\\', '“', '”', '‘', '’']) {
        query
            .split(' ')
            .filter(|term| !term.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        query.to_owned()
    }
}

/// This turn's search budget: `search_max` calls at most, counted in `used`.
pub struct TurnLimits {
    pub bing: bool,
    pub ddg: bool,
    pub public_dns: bool,
    pub search_max: u32,
    pub used: AtomicU32,
    successes: Mutex<HashMap<SearchKey, SearchResult>>,
}

impl Default for TurnLimits {
    fn default() -> Self {
        Self::new(20)
    }
}

impl TurnLimits {
    pub fn new(search_max: u32) -> Self {
        Self::with_sources(search_max, true, true, false)
    }

    pub fn with_sources(search_max: u32, bing: bool, ddg: bool, public_dns: bool) -> Self {
        Self {
            bing,
            ddg,
            public_dns,
            search_max: search_max.clamp(1, 200),
            used: AtomicU32::new(0),
            successes: Mutex::new(HashMap::new()),
        }
    }

    /// Coalesce equivalent plain requests in this turn. A failed or cancelled lookup leaves the cell empty.
    pub async fn search_once(
        &self,
        query: &str,
        max_results: u32,
        fetch: impl Future<Output = Result<String>>,
    ) -> Result<String> {
        let result = self
            .successes
            .lock()
            .map_err(|_| anyhow::anyhow!("Search result cache is unavailable"))?
            .entry((search_query_key(query), max_results))
            .or_default()
            .clone();
        result.get_or_try_init(|| fetch).await.cloned()
    }
}

/// An invocation-local capture. Direct reads are chosen by the host, never by tool input.
#[derive(Default)]
pub struct WebReadCapture {
    pub exact: bool,
    pub direct: bool,
    observation: std::sync::OnceLock<(WebReceipt, usize)>,
}

impl WebReadCapture {
    pub fn exact() -> Self {
        Self {
            exact: true,
            ..Self::direct()
        }
    }

    pub fn direct() -> Self {
        Self {
            direct: true,
            ..Self::default()
        }
    }

    pub fn set(&self, receipt: WebReceipt) {
        self.record(receipt, 0);
    }

    pub fn record(&self, receipt: WebReceipt, body_start: usize) {
        let _ = self.observation.set((receipt, body_start));
    }

    pub fn get(&self) -> Option<&WebReceipt> {
        self.observation.get().map(|(receipt, _)| receipt)
    }

    /// The part of the exact tool response derived from the page, excluding host framing.
    pub fn page_body<'a>(&self, output: &'a str) -> Option<&'a str> {
        let (WebReceipt::Page { .. }, start) = self.observation.get()? else {
            return None;
        };
        output.get(*start..)
    }
}
