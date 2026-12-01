//! Searching: `glob` (find files by name) and `grep` (find lines by content).
//!
//! Split out of `fs.rs` when that module doubled: reading one file and walking a whole tree are
//! different concerns, and the walker below is the only thing here that has to think about
//! directories at all.
//!
//! Both tools exist because their absence had a cost: without them "find the file that holds X"
//! was a `list_dir` staircase, and on a machine with `JEEVES_EXEC` off the honest answer to "search
//! for it" was "I have no way to search" — the least defensible sentence an agent can say about
//! its own working directory. Neither needs a shell: they walk the tree themselves.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

use crate::Tool;
use crate::fs::{expand_tilde, resolve_against_cwd};

/// Directories a recursive search never walks into.
///
/// Build output and dependency trees dwarf the code in any real project: a `grep` that returns
/// forty thousand hits from `node_modules` is worse than no `grep` at all. The list is fixed
/// rather than configurable — a switch here would be one more thing to get wrong, and the tools
/// say what they skip, so a model that really needs to look inside `target/` can fall back to
/// `list_dir` + `read_file` (or `run_command`, which has its own gate).
const SEARCH_SKIP_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    "dist",
    "build",
    ".venv",
    "venv",
    "vendor",
    ".next",
    ".turbo",
    ".cache",
    ".jeeves",
];

/// Filesystem entries one search may visit before it stops. A tree big enough to blow past this
/// is being searched from the wrong root; saying so beats walking for a minute.
const SEARCH_MAX_VISITS: usize = 20_000;

/// Matches `glob` and `grep` return before they stop. Same reasoning as [`READ_MAX_LINES`]:
/// the model needs the shape of the answer, not the whole thing — it can narrow the query.
pub(crate) const SEARCH_MAX_MATCHES: usize = 200;

/// Files larger than this are not searched: minified bundles, logs and sqlite blobs are not
/// where the answer to "where is this defined" lives, and reading them costs more than it gives.
pub(crate) const GREP_MAX_FILE_BYTES: u64 = 2_000_000;

/// Characters kept per matched line. One line of a minified file can be a megabyte; the
/// interesting part is where the match starts, not the rest of the line.
pub(crate) const GREP_MAX_LINE_CHARS: usize = 240;

/// Context lines `grep` shows either side of a match, at most. More than this turns a search
/// into a file read; the point of `context` is to spare a `read_file` for the neighbourhood, not
/// to page through the file.
pub(crate) const GREP_MAX_CONTEXT: usize = 20;

/// Depth-first file walk, sorted at every level so two runs on one tree agree.
///
/// `visit` gets each **file** and returns `false` to stop the walk early (a cap was hit).
/// Returns whether it stopped early. Symlinks are skipped: a link into `/` would walk the disk
/// twice, and saying nothing about it is cheaper than explaining a sixty-second tool call.
pub(crate) fn walk_files(root: &Path, visit: &mut impl FnMut(&Path) -> bool) -> bool {
    let mut stack = vec![root.to_path_buf()];
    let mut visits = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(reader) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = reader.filter_map(Result::ok).collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            visits += 1;
            if visits > SEARCH_MAX_VISITS {
                return true;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                let name = entry.file_name();
                if SEARCH_SKIP_DIRS.contains(&name.to_string_lossy().as_ref()) {
                    continue;
                }
                stack.push(entry.path());
            } else if file_type.is_file() && !visit(&entry.path()) {
                return true;
            }
        }
    }
    false
}

/// `*` and `?` inside one path segment — the usual recursive matcher, written out because
/// pulling in a glob crate for forty lines would cost more than it saves.
fn wildcard(pattern: &[u8], text: &[u8]) -> bool {
    match pattern.first() {
        None => text.is_empty(),
        Some(b'*') => (0..=text.len()).any(|skip| wildcard(&pattern[1..], &text[skip..])),
        Some(b'?') => !text.is_empty() && wildcard(&pattern[1..], &text[1..]),
        Some(&byte) => text.first() == Some(&byte) && wildcard(&pattern[1..], &text[1..]),
    }
}

fn match_segments(pattern: &[&str], text: &[&str]) -> bool {
    match pattern.first() {
        None => text.is_empty(),
        Some(&"**") => (0..=text.len()).any(|skip| match_segments(&pattern[1..], &text[skip..])),
        Some(segment) => {
            !text.is_empty()
                && wildcard(segment.as_bytes(), text[0].as_bytes())
                && match_segments(&pattern[1..], &text[1..])
        }
    }
}

/// Match a pattern against a path relative to the search root.
///
/// A pattern with no `/` is matched against the **file name** at any depth — `*.rs` is what a
/// model writes when it means "every Rust file", and requiring `**/*.rs` for that is a trap.
pub(crate) fn glob_match(pattern: &str, relative: &str) -> bool {
    let pattern = pattern.trim_start_matches("./");
    let relative = relative.trim_start_matches("./");
    if pattern.contains('/') {
        let segments: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
        let text: Vec<&str> = relative.split('/').filter(|s| !s.is_empty()).collect();
        return match_segments(&segments, &text);
    }
    let name = relative.rsplit('/').next().unwrap_or(relative);
    wildcard(pattern.as_bytes(), name.as_bytes())
}

/// Resolve a search root the same way the other read tools do (`~`, then the turn's cwd).
pub(crate) fn search_root(ctx: &crate::ToolCtx, args: &Value) -> Result<(String, PathBuf)> {
    let raw = args
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(".");
    let root = resolve_against_cwd(ctx, expand_tilde(raw));
    if !root.is_dir() {
        return Err(anyhow!(
            "{raw} is not a directory (search a directory; read a file with read_file)."
        ));
    }
    Ok((raw.to_string(), root))
}

/// How a found path is shown: relative to the root, so a hundred results stay readable.
pub(crate) fn display_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

pub fn glob_tool() -> Tool {
    Tool {
        name: "glob".to_string(),
        description: "List a directory or find files by name pattern. With no `pattern`, it lists `path` (directories first, then files with sizes, 500 entries at most) — use that first to check a path. With a `pattern`: `**` spans directories, `*` and `?` stay inside one, and a pattern with no `/` matches the file name at any depth (`*.rs` = every Rust file). Skips .git, node_modules, target, dist, build and other dependency trees. Use it to locate a file; use grep to find where something is written."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "pattern": {
                    "type": "string",
                    "description": "The pattern, e.g. `**/*.ts`, `src/**/mod.rs`, `*.toml`. Leave it out to list `path` instead."
                },
                "path": {
                    "type": "string",
                    "description": "The directory to search from (default: the working directory). ~ is expanded."
                }
            },
            "required": []
        }),
        handler: Arc::new(|ctx, args| {
            Box::pin(async move {
                let has_pattern = args
                    .get("pattern")
                    .and_then(Value::as_str)
                    .is_some_and(|p| !p.trim().is_empty());
                if has_pattern {
                    execute_glob(&ctx, &args).await
                } else {
                    crate::fs::execute_list(&ctx, &args).await
                }
            })
        }),
    }
}

async fn execute_glob(ctx: &crate::ToolCtx, args: &Value) -> Result<String> {
    let pattern = args
        .get("pattern")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("glob needs a `pattern` (e.g. `**/*.rs`)."))?
        .to_string();
    let (raw, root) = search_root(ctx, args)?;
    let walk_root = root.clone();
    let matcher = pattern.clone();
    let (matches, truncated) = tokio::task::spawn_blocking(move || {
        let mut hits: Vec<String> = Vec::new();
        let cut = walk_files(&walk_root, &mut |path| {
            let relative = display_path(&walk_root, path);
            if !glob_match(&matcher, &relative) {
                return true;
            }
            hits.push(relative);
            hits.len() < SEARCH_MAX_MATCHES
        });
        (hits, cut)
    })
    .await
    .map_err(|e| anyhow!("Could not run the search: {e}"))?;

    if matches.is_empty() {
        return Ok(format!(
            "No file under {raw} matches `{pattern}`. (Searches skip .git, node_modules, target, \
             dist, build and similar trees.)"
        ));
    }
    let total = matches.len();
    let mut out = matches.join("\n");
    out.push_str(&format!("\n\n[{total} file(s)]"));
    if truncated {
        out.push_str(&format!(
            "\n[Stopped at {SEARCH_MAX_MATCHES} — narrow the pattern or the path.]"
        ));
    }
    Ok(out)
}

pub fn grep_tool() -> Tool {
    Tool {
        name: "grep".to_string(),
        description: "Search file contents and return `path:line: text` for every match. With `context`, each match also brings the lines around it (`path-N- text`), overlapping ranges merge — one call then replaces a grep followed by read_file. Matching is plain text, not a regex; for patterns this cannot express, run_command (JEEVES_EXEC=1) has the real thing. Skips .git, node_modules, target, dist, build, binary files and anything over 2 MB. Use it to find where something is defined or used."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "pattern": {
                    "type": "string",
                    "description": "The text to look for, e.g. `fn main` or `context_window`."
                },
                "path": {
                    "type": "string",
                    "description": "The directory to search (default: the working directory). ~ is expanded."
                },
                "glob": {
                    "type": "string",
                    "description": "Only search files whose name matches this pattern, e.g. `*.rs`."
                },
                "ignore_case": {
                    "type": "boolean",
                    "description": "Match case-insensitively (default false)."
                },
                "context": {
                    "type": "integer",
                    "description": "Lines to show before and after each match (0–20, default 0). Saves a read_file when you need the neighbourhood, not just the line."
                }
            },
            "required": ["pattern"]
        }),
        handler: Arc::new(|ctx, args| Box::pin(async move { execute_grep(&ctx, &args).await })),
    }
}

async fn execute_grep(ctx: &crate::ToolCtx, args: &Value) -> Result<String> {
    let pattern = args
        .get("pattern")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("grep needs a `pattern` (the text to look for)."))?
        .to_string();
    let filter = args
        .get("glob")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let ignore_case = args
        .get("ignore_case")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let context = args
        .get("context")
        .and_then(Value::as_i64)
        .map(|n| n.clamp(0, GREP_MAX_CONTEXT as i64) as usize)
        .unwrap_or(0);
    let (raw, root) = search_root(ctx, args)?;
    let walk_root = root.clone();
    let needle = if ignore_case {
        pattern.to_lowercase()
    } else {
        pattern.clone()
    };
    let (hits, truncated, total) = tokio::task::spawn_blocking(move || {
        let mut hits: Vec<String> = Vec::new();
        let mut total: usize = 0;
        let cut = walk_files(&walk_root, &mut |path| {
            let relative = display_path(&walk_root, path);
            if let Some(filter) = &filter
                && !glob_match(filter, &relative)
            {
                return true;
            }
            let Ok(meta) = std::fs::metadata(path) else {
                return true;
            };
            if meta.len() > GREP_MAX_FILE_BYTES {
                return true;
            }
            let Ok(bytes) = std::fs::read(path) else {
                return true;
            };
            if bytes.iter().take(8 * 1024).any(|byte| *byte == 0) {
                return true;
            }
            let Ok(text) = String::from_utf8(bytes) else {
                return true;
            };
            let haystack: std::borrow::Cow<str> = if ignore_case {
                std::borrow::Cow::Owned(text.to_lowercase())
            } else {
                std::borrow::Cow::Borrowed(text.as_str())
            };
            if !haystack.contains(needle.as_str()) {
                return true;
            }
            let lines: Vec<&str> = text.lines().collect();
            let mut matched: Vec<usize> = Vec::new();
            for (index, line) in lines.iter().enumerate() {
                let candidate: std::borrow::Cow<str> = if ignore_case {
                    std::borrow::Cow::Owned(line.to_lowercase())
                } else {
                    std::borrow::Cow::Borrowed(line)
                };
                if !candidate.contains(&needle) {
                    continue;
                }
                matched.push(index);
                if total + matched.len() >= SEARCH_MAX_MATCHES {
                    break;
                }
            }
            if matched.is_empty() {
                return true;
            }
            let shown = |index: usize| -> String {
                lines[index].chars().take(GREP_MAX_LINE_CHARS).collect()
            };
            if context == 0 {
                for index in &matched {
                    hits.push(format!(
                        "{relative}:{}: {}",
                        index + 1,
                        shown(*index).trim_end()
                    ));
                }
            } else {
                hits.push(context_block(&relative, &lines, &matched, context, shown));
            }
            total += matched.len();
            total < SEARCH_MAX_MATCHES
        });
        (hits, cut, total)
    })
    .await
    .map_err(|e| anyhow!("Could not run the search: {e}"))?;

    if total == 0 {
        return Ok(format!(
            "No match for `{pattern}` under {raw}. (Searches skip .git, node_modules, target, \
             dist, build, binary files and anything over 2 MB.)"
        ));
    }
    let mut out = hits.join("\n");
    out.push_str(&format!("\n\n[{total} match(es)]"));
    if truncated {
        out.push_str(&format!(
            "\n[Stopped at {SEARCH_MAX_MATCHES} — narrow the pattern, the path or the glob.]"
        ));
    }
    Ok(out)
}

/// The matches of one file with their context: ranges that touch or overlap merge into one, so a
/// cluster of hits prints its neighbourhood once. A match keeps `path:N:`; a context line is
/// `path-N-`, the shape `grep -C` uses.
fn context_block(
    relative: &str,
    lines: &[&str],
    matched: &[usize],
    context: usize,
    shown: impl Fn(usize) -> String,
) -> String {
    let last = lines.len().saturating_sub(1);
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for index in matched {
        let start = index.saturating_sub(context);
        let end = (*index + context).min(last);
        match ranges.last_mut() {
            Some(tail) if start <= tail.1.saturating_add(1) => tail.1 = tail.1.max(end),
            _ => ranges.push((start, end)),
        }
    }
    let mut block = String::new();
    let mut next_match = matched.iter().peekable();
    for (start, end) in ranges {
        for index in start..=end {
            while next_match.peek().is_some_and(|m| **m < index) {
                next_match.next();
            }
            let text = shown(index);
            if next_match.peek().is_some_and(|m| **m == index) {
                block.push_str(&format!("{relative}:{}: {}\n", index + 1, text.trim_end()));
            } else {
                block.push_str(&format!("{relative}-{}- {}\n", index + 1, text.trim_end()));
            }
        }
    }
    block.trim_end().to_string()
}

/// A bounded, best-effort index of common source declarations. This is not a parser.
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
                    Some(crate::require_str(&args, "symbol")?)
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
