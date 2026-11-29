//! Host-observed tool outcomes, web provenance and constrained public-read plans.
#[allow(clippy::module_inception)]
pub mod evidence;
use serde_json::Value;

/// Provenance reported by the actual web handler, independently of model-facing text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WebReceipt {
    SearchLeads,
    Page {
        requested: String,
        /// Host extractors currently return only text, without an effective URL.
        effective: Option<String>,
        complete: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutcome {
    /// The id the model minted for this call (matches its `tool_use` block) — what a client
    /// uses to settle the row it opened on `ToolStart`.
    pub tool_use_id: String,
    pub name: String,
    pub input: serde_json::Value,
    pub output: String,
    pub success: bool,
    pub duration_ms: i64,
    /// Host-owned provenance for this invocation, not model text or recovered history.
    pub web_receipt: Option<WebReceipt>,
}

impl ToolOutcome {
    pub fn ok(&self) -> bool {
        self.success
    }
}

pub type SearchRefinement = Box<dyn FnOnce(&str) -> Option<Value> + Send>;
pub type ReadFollow = Box<dyn Fn(&ToolOutcome) -> Option<Value> + Send>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WebTool {
    Search,
    Fetch,
}

impl WebTool {
    pub fn name(self) -> &'static str {
        match self {
            Self::Search => "search_web",
            Self::Fetch => "fetch_url",
        }
    }
}

/// A bounded host-selected web lookup, with one optional refinement and one follow-up read.
pub struct WebPreflight {
    pub initial: (WebTool, Value),
    pub refine: Option<SearchRefinement>,
    pub follow: Option<ReadFollow>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ToolOutput {
    pub success: bool,
    pub text: String,
}

impl ToolOutput {
    pub fn success(text: String) -> Self {
        Self {
            success: true,
            text,
        }
    }

    pub fn failure(text: String) -> Self {
        Self {
            success: false,
            text,
        }
    }
}
