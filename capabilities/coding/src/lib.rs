//! Read-only code navigation over the authorized workspace.
pub mod checkpoint;
pub mod edit_checks;
pub mod worktree;
use jeeves_tools::{Tool, ToolEffect, ToolRegistry, require_str, search::search_root};
use serde_json::json;
use std::sync::Arc;
mod code_map;

pub fn register(tools: &mut ToolRegistry) {
    tools.register_with_effect(find_symbol_tool(), ToolEffect::Read);
    tools.register_with_effect(repo_map_tool(), ToolEffect::Read);
}
pub(crate) fn declaration(line: &str) -> Option<&str> {
    let mut text = line.trim_start();
    for prefix in ["pub ", "export ", "default ", "async ", "static "] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest;
        }
    }
    for keyword in [
        "fn ",
        "struct ",
        "enum ",
        "trait ",
        "type ",
        "class ",
        "interface ",
        "function ",
        "def ",
        "const ",
        "let ",
    ] {
        if let Some(rest) = text.strip_prefix(keyword) {
            let name = rest
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .next()?;
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

fn code_tool(name: &str, description: &str, symbol: bool) -> Tool {
    Tool {
        name: name.to_string(),
        description: description.to_string(),
        input_schema: json!({"type":"object","properties":{"path":{"type":"string"},"symbol":{"type":"string"}},"required":if symbol {vec!["symbol"]} else {vec![]}}),
        handler: Arc::new(move |ctx, args| {
            Box::pin(async move {
                let needle = if symbol {
                    Some(require_str(&args, "symbol")?)
                } else {
                    None
                };
                let (_, root) = search_root(&ctx, &args)?;
                crate::code_map::navigate(root, needle).await
            })
        }),
    }
}

pub fn find_symbol_tool() -> Tool {
    code_tool(
        "find_symbol",
        "Find common source declarations by exact name. Best-effort text parsing; bounded and read-only.",
        true,
    )
}
pub fn repo_map_tool() -> Tool {
    code_tool(
        "repo_map",
        "List common source declarations under a directory. Best-effort text parsing; bounded and read-only.",
        false,
    )
}

#[cfg(test)]
mod tests;

mod installation;
pub use installation::Pack;
