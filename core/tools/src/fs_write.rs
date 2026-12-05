//! Write tools: `write_file` (whole-file write) and `edit` (one unique-match replacement; the
//! tolerant matching tiers live in `edit_match`).
//!
//! **Off by default** (`runtime.write_enabled=1` registers them; off, the model can't even see the names).
//! The trust boundary is `crate::roots` — the chosen workspace plus
//! configured extra roots and system temporary directories in ordinary turns. There is no
//! process sandbox here (the write happens in-process), so the containment check is the hard
//! gate: outside the roots is refused before approval is ever consulted — approval only ever
//! unlocks a write that is already inside the boundary, never one outside it.
//!
//! The Jeeves home is deliberately **not** a root: an assistant with a workspace must not wander
//! into its own control plane (`settings.json`, `hooks.json`, memory, skills).
//!
//! Like every tool: **refusals and failures are `Error: …` text, never Err** — the loop keeps going.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

use crate::approval::{ApprovalBroker, RememberTarget};
use crate::edit_match::{Located, fit_line_endings, locate, miss_hint};
use crate::{Tool, ToolCtx, require_str};

/// Raw string argument — **no trimming**. `require_str` trims, which is right for
/// commands and paths but would silently corrupt file content: a trailing newline or
/// leading spaces are part of the file, and a write tool must not "tidy" its data.
fn raw_str(args: &Value, key: &str) -> Result<String> {
    match args.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        None | Some(Value::Null) => Err(anyhow!("Missing parameter '{key}'")),
        Some(v) => Err(anyhow!("Parameter '{key}' should be a string, got {v}")),
    }
}

/// One write may carry at most 1 MiB. A note fits easily; a dataset should go through
/// `run_command` (where output spills) or a proper channel — a context window is not a disk.
pub const MAX_WRITE_BYTES: usize = 1_000_000;

/// How many context lines a change hunk shows around the edited region.
const DIFF_CONTEXT: usize = 3;
/// Cap on rendered hunk lines before it is truncated (with an honest note).
const DIFF_MAX_LINES: usize = 40;

/// The write policy fixed at startup (from `runtime.write_enabled` / `runtime.approval`).
#[derive(Debug, Clone, Default)]
pub struct WritePolicy {
    /// `runtime.approval == "on-request"`: **every** write asks once before it lands.
    /// Writes are rare and consequential, and there is no allow table to match, so
    /// on-request means "ask each time". Default (`never`) = inside the roots, no asking.
    pub approval: bool,
    /// Seconds to wait for a human answer (`runtime.approval_timeout_secs`).
    pub approval_timeout_secs: i64,
    /// Extra writable roots (`runtime.exec_writable_roots` — shared with the exec sandbox:
    /// one variable, one meaning — "where Jeeves may put bytes").
    pub extra_roots: Vec<PathBuf>,
    pub writable_ceiling: Option<Vec<PathBuf>>,
    /// Directories a human answered "always"/"this session" to: writes inside them are not asked
    /// about again. The persisted ones (`settings.json` `write_allow_dirs`) are loaded into this
    /// same cell at startup, and a fresh yes is pushed here at once — an approval that only takes
    /// effect after a restart is not what the click promised.
    ///
    /// This **never widens the boundary**: binding the write target runs first, so an approved directory
    /// outside the writable roots unlocks nothing.
    pub approved_dirs: Arc<Mutex<Vec<PathBuf>>>,
}

/// **The single containment rule** — see `jeeves_state::workspace`. Re-exported here so the write
/// tools and the task verifier cannot drift into two different definitions of "inside".
pub use jeeves_workspace::inside_workspace;

/// Already covered by a directory someone said yes to ("always allow in this session" / "remember this one")?
///
/// A poisoned lock reads as "nothing approved" — asking once more is a safe fallback, skipping the
/// question is not.
fn covered_by_approval(policy: &WritePolicy, path: &Path) -> bool {
    let dirs = match policy.approved_dirs.lock() {
        Ok(dirs) => dirs,
        Err(poisoned) => poisoned.into_inner(),
    };
    dirs.iter().any(|dir| inside_workspace(path, dir).is_ok())
}

/// Ask once when `runtime.approval=on-request`. Silence, timeout, no broker — all refusals.
pub(crate) async fn pass_write_gate(
    tool: &str,
    path: &Path,
    preview: &str,
    policy: &WritePolicy,
    mounts: &[crate::roots::WriteMount],
    unlink: bool,
    approval: Option<Arc<dyn ApprovalBroker>>,
) -> Result<crate::write_target::WriteTarget, String> {
    let target =
        crate::write_target::WriteTarget::bind(path, mounts, unlink).map_err(|e| e.to_string())?;
    if covered_by_approval(policy, path) || !policy.approval {
        return Ok(target);
    }
    let Some(broker) = approval else {
        return Err(
            "runtime.approval=on-request is set, so a write needs to ask you — but nobody can answer (only a prompt from the terminal or the cockpit has somebody to answer it), so this write did not happen."
                .to_string(),
        );
    };
    let request = crate::approval::ApprovalRequest {
        tool: tool.to_string(),
        args_preview: preview.to_string(),
        reason: format!(
            "Write {path:?} (inside the writable scope; in on-request mode every write asks first)"
        ),
        timeout_secs: policy.approval_timeout_secs,
        remember: path
            .parent()
            .map(|dir| RememberTarget::Directory(dir.to_path_buf())),
        action: None,
    };
    let outcome = broker.request(request).await;
    if outcome.approved() {
        Ok(target)
    } else {
        Err(outcome.refusal("write"))
    }
}

/// The gate — the pattern every tool that changes **one** file has to pass.
///
/// Written once because it had been written out three times: whether a new file tool was safe
/// could only be answered by diffing it against `write_file`, and the day one copy forgot the
/// roots check would be the day the boundary stopped holding. `shown` is the path as the model
/// wrote it, which is what the approval question quotes.
pub(crate) async fn admit(
    ctx: &ToolCtx,
    tool: &str,
    path: &Path,
    shown: &str,
    policy: &WritePolicy,
) -> Result<crate::write_target::WriteTarget> {
    let approval = ctx.approval.clone();
    let mounts =
        crate::roots::file_mounts(ctx, &policy.extra_roots, policy.writable_ceiling.as_deref());
    pass_write_gate(tool, path, shown, policy, &mounts, false, approval)
        .await
        .map_err(anyhow::Error::msg)
}

/// Shared checks for content the model hands us: no NUL bytes (binary in a text tool),
/// no oversized payloads. `what` names the argument in the error text.
pub(crate) fn check_content(content: &str, what: &str) -> Result<()> {
    if content.contains('\0') {
        return Err(anyhow!(
            "{what} contains a NUL byte (probably binary content) — write_file / edit only write text; for binary use run_command (needs runtime.exec_enabled=1)."
        ));
    }
    if content.len() > MAX_WRITE_BYTES {
        return Err(anyhow!(
            "{what} is {} bytes, over the {MAX_WRITE_BYTES} per-write limit. Split large files, or use run_command (needs runtime.exec_enabled=1).",
            content.len()
        ));
    }
    Ok(())
}

/// Read an existing file as text for `edit`, with the same honesty rules as `read_file`.
pub(crate) fn read_text(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::InvalidData {
            anyhow!("{path:?} is not UTF-8 text (probably a binary file) — edit only changes text files.")
        } else {
            anyhow!("Could not read {path:?}: {e}")
        }
    })
}

fn hunk_line(out: &mut String, marker: char, line: &str, rendered: &mut usize) {
    if *rendered < DIFF_MAX_LINES {
        out.push('\n');
        out.push(marker);
        out.push(' ');
        out.push_str(line);
    }
    *rendered += 1;
}

/// Render what changed as a compact unified-style hunk: common head/tail lines stay
/// shared, the differing middle shows as `-`/`+` with `DIFF_CONTEXT` lines of context.
/// Pure function — unit tests pin the format.
pub(crate) fn render_change(old: Option<&str>, new: &str) -> String {
    let Some(old) = old else {
        return format!("(new, {} lines)", new.lines().count().max(1));
    };
    let (old_lines, new_lines): (Vec<&str>, Vec<&str>) =
        (old.lines().collect(), new.lines().collect());
    let (prefix, suffix) = common_edges(&old_lines, &new_lines);
    let removed = &old_lines[prefix..old_lines.len() - suffix];
    let added = &new_lines[prefix..new_lines.len() - suffix];
    if removed.is_empty() && added.is_empty() {
        return "(content unchanged)".to_string();
    }

    let ctx_start = prefix.saturating_sub(DIFF_CONTEXT);
    let ctx_end_old = (old_lines.len() - suffix + DIFF_CONTEXT).min(old_lines.len());
    let ctx_end_new = (new_lines.len() - suffix + DIFF_CONTEXT).min(new_lines.len());

    let mut out = format!(
        "@@ -{},{} +{},{} @@",
        ctx_start + 1,
        ctx_end_old - ctx_start,
        ctx_start + 1,
        ctx_end_new - ctx_start
    );
    let mut rendered = 0usize;
    for line in &old_lines[ctx_start..prefix] {
        hunk_line(&mut out, ' ', line, &mut rendered);
    }
    for line in removed {
        hunk_line(&mut out, '-', line, &mut rendered);
    }
    for line in added {
        hunk_line(&mut out, '+', line, &mut rendered);
    }
    for line in &new_lines[new_lines.len() - suffix..ctx_end_new] {
        hunk_line(&mut out, ' ', line, &mut rendered);
    }
    if rendered > DIFF_MAX_LINES {
        use std::fmt::Write as _;
        let _ = write!(
            out,
            "\n[diff truncated: rendering the first {DIFF_MAX_LINES} lines only — use read_file for the whole thing.]"
        );
    }
    out
}

fn common_edges<T: PartialEq>(old: &[T], new: &[T]) -> (usize, usize) {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (prefix, suffix)
}

fn write_summary(old: Option<&str>, new: &str) -> String {
    let Some(old) = old else {
        return format!("(new, {} lines)", new.lines().count());
    };
    let old: Vec<_> = old.split_inclusive('\n').collect();
    let new: Vec<_> = new.split_inclusive('\n').collect();
    let (prefix, suffix) = common_edges(&old, &new);
    format!(
        "(was {} lines; changed span @@ -{},{} +{},{} @@)",
        old.len(),
        prefix + 1,
        old.len() - prefix - suffix,
        prefix + 1,
        new.len() - prefix - suffix
    )
}

/// The `write_file` registered into the tool table. Only registered when `runtime.write_enabled=1`.
pub fn write_file(policy: WritePolicy) -> Tool {
    let policy = Arc::new(policy);
    Tool {
        name: "write_file".to_string(),
        description: "Create or replace a UTF-8 file. For changes to existing files prefer edit or apply_patch. Writes share the shell’s writable roots."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "File path. Missing parent directories are created."},
                "content": {"type": "string", "description": "Full replacement text, up to 1 MB."}
            },
            "required": ["path", "content"]
        }),
        handler: Arc::new(move |ctx: ToolCtx, args: Value| {
            let policy = policy.clone();
            Box::pin(async move {
                let raw = require_str(&args, "path")?;
                let content = raw_str(&args, "content")?;
                check_content(&content, "content")?;
                let path = crate::fs::resolve_against_cwd(&ctx, crate::fs::expand_tilde(&raw));
                crate::file_seen::check(&ctx.session_id, &path, &raw)
                    .map_err(|why| anyhow!("{why}"))?;

                let target = admit(&ctx, "write_file", &path, &raw, &policy).await?;

                let old = if path.is_file() {
                    Some(read_text(&path)?)
                } else {
                    None
                };
                if old.as_deref() == Some(content.as_str()) {
                    return Ok(format!(
                        "The content is unchanged, nothing was written: {path:?} ({} lines / {} bytes)",
                        content.lines().count().max(1),
                        content.len()
                    ));
                }

                target.write(&content).map_err(|e| anyhow!("Could not write {path:?}: {e}"))?;
                crate::file_seen::record(&ctx.session_id, &path);
                Ok(format!(
                    "Wrote {path:?}: {} lines / {} bytes {}",
                    content.lines().count(),
                    content.len(),
                    write_summary(old.as_deref(), &content)
                ))
            })
        }),
    }
}

/// The `edit` registered into the tool table. Only registered when `runtime.write_enabled=1`.
pub fn edit(policy: WritePolicy) -> Tool {
    let policy = Arc::new(policy);
    Tool {
        name: "edit".to_string(),
        description: "Replace one unique stretch of existing text. Copy it without read_file line numbers; preserve indentation. Include context to disambiguate."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Existing file."},
                "old_string": {"type": "string", "description": "Text to match once."},
                "new_string": {"type": "string", "description": "Replacement text."}
            },
            "required": ["path", "old_string", "new_string"]
        }),
        handler: Arc::new(move |ctx: ToolCtx, args: Value| {
            let policy = policy.clone();
            Box::pin(async move {
                let raw = require_str(&args, "path")?;
                let old_string = raw_str(&args, "old_string")?;
                let new_string = raw_str(&args, "new_string")?;
                if old_string.is_empty() {
                    return Err(anyhow!("old_string must not be empty (use write_file to rewrite a whole file)."));
                }
                if old_string == new_string {
                    return Err(anyhow!("old_string and new_string are the same — there is nothing to change."));
                }
                let path = crate::fs::resolve_against_cwd(&ctx, crate::fs::expand_tilde(&raw));
                if !path.is_file() {
                    return Err(anyhow!(
                        "File not found: {raw} (edit only changes files that exist; use write_file to create one)"
                    ));
                }
                check_content(&new_string, "new_string")?;
                crate::file_seen::check(&ctx.session_id, &path, &raw)
                    .map_err(|why| anyhow!("{why}"))?;

                let target = admit(&ctx, "edit", &path, &raw, &policy).await?;

                let old = read_text(&path)?;
                let (range, tier) = match locate(&old, &old_string) {
                    Located::One { range, tier } => (range, tier),
                    Located::Many { count, tier } => {
                        let how = tier.note().map_or(String::new(), |note| format!(" ({note})"));
                        return Err(anyhow!(
                            "old_string occurs {count} times in {raw}{how} — edit replaces exactly one match. Include the surrounding lines so it becomes unique."
                        ));
                    }
                    Located::Nothing => {
                        let hint = miss_hint(&old, &old_string, &new_string)
                            .map_or(String::new(), |hint| format!("\n{hint}"));
                        return Err(anyhow!(
                            "old_string was not found in {raw} (0 occurrences, also after normalizing line endings, quotes, dashes and trailing whitespace). read_file first to confirm the text — indentation must match.{hint}"
                        ));
                    }
                };

                let replacement = fit_line_endings(&old[range.clone()], &new_string, tier);
                let mut new_content = old.clone();
                new_content.replace_range(range, &replacement);
                if new_content == old {
                    return Err(anyhow!(
                        "The matched text already equals new_string — there is nothing to change."
                    ));
                }
                target.write(&new_content)
                    .map_err(|e| anyhow!("Could not write {path:?}: {e}"))?;
                crate::file_seen::record(&ctx.session_id, &path);
                let note = tier.note().map_or(String::new(), |note| format!(" ({note})"));
                let result = format!(
                    "Edited {path:?}: 1 replacement{note}\n{}",
                    render_change(Some(&old), &new_content)
                );
                Ok(crate::edit_checks::append(&ctx, result).await)
            })
        }),
    }
}
