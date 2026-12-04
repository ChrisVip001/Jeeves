//! Optional behavior defaults supplied by a profile's runtime table.
use serde::Deserialize;
use std::path::PathBuf;

macro_rules! runtime_defaults {
    ($($name:ident: $ty:ty),+ $(,)?) => {
        #[derive(Default, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        pub struct RuntimeDefaults { $(pub $name: Option<$ty>,)+ }

        impl RuntimeDefaults {
            pub fn apply(self, settings: &mut crate::Settings) {
                $(if let Some(value) = self.$name { settings.$name = value.into(); })+
            }
        }
    };
}

runtime_defaults! {
    goal_max_rounds: i32,
    llm_retries: i32,
    thinking_budget: i32,
    llm_timeout_secs: i64,
    max_tokens: i32,
    history_turns: i32,
    context_window: u32,
    compact_threshold: f64,
    resume_max_age_minutes: i32,
    consolidate_every: i32,
    ledger_inline_max: i32,
    retrieval_top_k: i32,
    soul_mode: String,
    skill_index_tokens: i32,
    search_bing: bool,
    search_ddg: bool,
    search_mcp: bool,
    public_dns: bool,
    search_max_per_turn: u32,
    skill_body_tokens: i32,
    tool_policy: String,
    context_warn_ratio: i32,
    dispatchers: Vec<String>,
    notify_enabled: bool,
    delegate_enabled: bool,
    tool_result_total_chars: i64,
    tool_result_max_chars: i64,
    tool_result_keep_recent: i32,
    turn_token_budget: i64,
    browser_view_only: bool,
    exec_enabled: bool,
    write_enabled: bool,
    exec_allow: Vec<String>,
    exec_timeout_secs: i64,
    exec_foreground_timeout_secs: i64,
    approval: String,
    approval_timeout_secs: i64,
    exec_network: bool,
    exec_writable_roots: Vec<PathBuf>,
    write_allow_dirs: Vec<PathBuf>,
}
