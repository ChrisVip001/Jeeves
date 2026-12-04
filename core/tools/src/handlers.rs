//! Built-in tools.
//!
//! Every tool's output **states truthfully where the result landed** (local file, state.db table).
//! Not politeness: the model relays it to the user; clear text avoids a false "synced to the cloud".

use std::sync::Arc;

use serde_json::{Value, json};

use crate::{Tool, ToolCtx, require_str};

/// Widens the session's tool table (`JEEVES_TOOL_POLICY=deferred`).
///
/// The model sees `find_tools` plus the tools every turn needs; everything else is one
/// search away. Discovery only changes the schema view of tools already authorized for this session.
pub fn find_tools() -> Tool {
    Tool {
        name: "find_tools".to_string(),
        description: "Open authorized tools for the next request. Supply comma-separated exact names together, or search by capability keyword."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Exact tool names separated by commas, or one capability search."}
            },
            "required": ["query"]
        }),
        handler: Arc::new(|ctx: ToolCtx, args: Value| {
            Box::pin(async move {
                let query = require_str(&args, "query")?;
                let Some(activate) = ctx.activate else {
                    return Ok(
                        "The tool table is already complete; there are no hidden tools — just use what you have.".to_string()
                    );
                };
                let opened = activate(&query);
                if opened.is_empty() {
                    return Ok(format!(
                        "No match for \"{query}\". Use exact names for a comma-separated list, or a single capability keyword."
                    ));
                }
                Ok(format!(
                    "Opened {} tools, usable from your next call: {}",
                    opened.len(),
                    opened.join("、")
                ))
            })
        }),
    }
}

/// The full P2 built-in tool set. More get added behind flags later — the registry is assembled
/// **explicitly**: no macros, no directory scanning, so "why is this tool here" is checkable at a glance.
pub fn build_default() -> crate::ToolRegistry {
    build_default_with_web(None)
}

pub fn build_default_with_web(primary: Option<crate::Handler>) -> crate::ToolRegistry {
    let mut registry = crate::ToolRegistry::new();
    registry.register(find_tools());
    registry.register(crate::messages::send_message());
    if primary.is_some() || crate::web::search_ready() {
        registry.register(crate::web::search_web_with_primary(primary.clone()));
    }
    registry.register(crate::web::fetch_url_with_primary(primary));
    let reader = crate::fs::read_file();
    registry.set_workspace_reader(reader.handler.clone());
    registry.register(reader);
    registry.register(crate::search::glob_tool());
    registry.register(crate::search::grep_tool());
    registry.register_with_effect(crate::search::find_symbol_tool(), crate::ToolEffect::Read);
    registry.register_with_effect(crate::search::repo_map_tool(), crate::ToolEffect::Read);
    registry
}
