//! `apply_patch`: a **patch**, not a file.
//!
//! `edit` replaces one exact string; `write_file` rewrites a whole file. Neither can express
//! "three hunks in two files" without either a 1:1 call each or shipping untouched bytes back.
//! This tool takes the `*** Begin Patch` text (the format codex uses, so models produce it
//! unprompted) and applies it **all or nothing**: every hunk is resolved in memory first, and a
//! single hunk that does not fit means nothing is written — a half-applied patch is worse than a
//! rejected one, because it looks like it worked.
//!
//! Parsing and application are pure functions ([`parse`], [`apply`]) so the rules are testable
//! without a filesystem or a sandbox; the tool wrapper only adds paths, the write gate and the
//! diff.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

use crate::fs_write::{WritePolicy, check_content, pass_write_gate, read_text, render_change};
use crate::{Tool, ToolCtx, require_str};

pub use jeeves_tool_api::patch_grammar::{Hunk, Op, PatchLine, parse};

/// The largest patch accepted. A patch is instructions, not a payload: one this big is a
/// `write_file` in disguise, and paying twice for it (parse + apply) helps nobody.
const MAX_PATCH_BYTES: usize = 512 * 1024;

/// Apply every hunk of one file, in order, all or nothing.
///
/// Matching is by **line sequence** from the previous hunk's end, so two identical hunks apply at
/// two different places instead of both hitting the first one. Exact lines are tried first, then
/// the tolerance `edit` uses (`edit_match::lines_equivalent`). A hunk that does not fit refuses
/// the whole file; a hunk that fits in more than one place takes the first one at or after the
/// cursor (that is what the surrounding context is for, and the diff we hand back shows where it
/// landed).
pub fn apply(current: &str, hunks: &[Hunk]) -> Result<String, String> {
    let trailing_newline = current.ends_with('\n');
    let mut lines: Vec<String> = current.lines().map(str::to_string).collect();
    let mut cursor = 0usize;

    for (index, hunk) in hunks.iter().enumerate() {
        let before: Vec<&String> = hunk
            .lines
            .iter()
            .filter_map(|line| match line {
                PatchLine::Context(text) | PatchLine::Remove(text) => Some(text),
                PatchLine::Add(_) => None,
            })
            .collect();
        let after: Vec<String> = hunk
            .lines
            .iter()
            .filter_map(|line| match line {
                PatchLine::Context(text) | PatchLine::Add(text) => Some(text.clone()),
                PatchLine::Remove(_) => None,
            })
            .collect();
        if before.is_empty() {
            return Err(format!(
                "Hunk {} (@@ {}) has only added lines and no context — there is no telling where it goes. Keep at least one unchanged line as an anchor.",
                index + 1,
                hunk.hint
            ));
        }

        let seek = |same: &dyn Fn(&str, &str) -> bool| {
            if before.len() > lines.len() {
                return None;
            }
            (cursor..=lines.len() - before.len()).find(|start| {
                lines[*start..*start + before.len()]
                    .iter()
                    .zip(&before)
                    .all(|(actual, expected)| same(actual, expected))
            })
        };
        let found = seek(&|actual, expected| actual == expected)
            .or_else(|| seek(&crate::edit_match::lines_equivalent));
        let Some(start) = found else {
            return Err(format!(
                "Hunk {} (@@ {}) matches nothing in the file. The context and removed lines must match the file (line endings, typographic quotes, dashes and trailing whitespace are tolerated; indentation is not) — read_file first, or write fewer context lines.",
                index + 1,
                hunk.hint
            ));
        };
        lines.splice(start..start + before.len(), after.iter().cloned());
        cursor = start + after.len();
    }

    let mut out = lines.join("\n");
    if trailing_newline && !out.is_empty() {
        out.push('\n');
    }
    Ok(out)
}

/// The `apply_patch` tool. Registered next to `write_file` / `edit`, only when `runtime.write_enabled=1`.
pub fn apply_patch(policy: WritePolicy) -> Tool {
    let policy = Arc::new(policy);
    Tool {
        name: "apply_patch".to_string(),
        description: "Apply matching hunks across files. Wrap in *** Begin Patch / *** End Patch. Use *** Update File: path, @@ and space/-/+ lines; *** Add File: path with + lines; or *** Delete File: path."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "patch": {"type": "string", "description": "Patch text (up to 512 KB)."}
            },
            "required": ["patch"]
        }),
        handler: Arc::new(move |ctx: ToolCtx, args: Value| {
            let policy = policy.clone();
            Box::pin(async move {
                let text = require_str(&args, "patch")?;
                if text.len() > MAX_PATCH_BYTES {
                    return Err(anyhow!(
                        "The patch is {} bytes, over the {MAX_PATCH_BYTES} limit — a patch that size is better done with write_file, or split into several.",
                        text.len()
                    ));
                }
                check_content(&text, "patch")?;
                let ops = match parse(&text) {
                    Ok(ops) => ops,
                    Err(why) => return Err(anyhow::anyhow!("the patch could not be parsed: {why}")),
                };

                let mut planned: Vec<(PathBuf, Option<String>, Option<String>)> = Vec::new();
                for op in &ops {
                    match op {
                        Op::Update { path, hunks } => {
                            let resolved = resolve(&ctx, path);
                            let old = if resolved.is_file() {
                                crate::file_seen::check(&ctx.session_id, &resolved, path)
                                    .map_err(|why| anyhow!("{why}"))?;
                                read_text(&resolved)?
                            } else {
                                return Err(anyhow!(
                                    "File not found: {path} (Update File only changes files that exist; create one with Add File)"
                                ));
                            };
                            let new = match apply(&old, hunks) {
                                Ok(new) => new,
                                Err(why) => return Err(anyhow::anyhow!("{path}: {why}")),
                            };
                            check_content(&new, "patch result")?;
                            planned.push((resolved, Some(old), Some(new)));
                        }
                        Op::Add { path, lines } => {
                            let resolved = resolve(&ctx, path);
                            if resolved.exists() {
                                return Err(anyhow!(
                                    "{path} already exists — Add File only creates new files (use Update File to change it)"
                                ));
                            }
                            let mut new = lines.join("\n");
                            if !new.is_empty() {
                                new.push('\n');
                            }
                            check_content(&new, "patch result")?;
                            planned.push((resolved, None, Some(new)));
                        }
                        Op::Delete { path } => {
                            let resolved = resolve(&ctx, path);
                            if !resolved.is_file() {
                                return Err(anyhow!("No such file to delete: {path}"));
                            }
                            crate::file_seen::check(&ctx.session_id, &resolved, path)
                                .map_err(|why| anyhow!("{why}"))?;
                            planned.push((resolved, None, None));
                        }
                    }
                }

                let approval = ctx.approval.clone();
                let mounts = crate::roots::file_mounts(&ctx, &policy.extra_roots, policy.writable_ceiling.as_deref());
                let mut targets = Vec::new();
                for (path, _, new) in &planned {
                    targets.push(pass_write_gate("apply_patch", path, &format!("{} files", planned.len()),
                        &policy, &mounts, new.is_none(), approval.clone()).await.map_err(anyhow::Error::msg)?);
                }

                let mut report = Vec::new();
                for ((path, old, new), target) in planned.iter().zip(targets) {
                    match (old, new) {
                        (Some(old), Some(new)) if old == new => {
                            report.push(format!("{}: content unchanged, nothing written", path.display()));
                        }
                        (_, Some(new)) => {
                            target.write(new)
                                .map_err(|e| anyhow!("Could not write {path:?}: {e}"))?;
                            crate::file_seen::record(&ctx.session_id, path);
                            report.push(format!(
                                "Changed {}: {} lines{}",
                                path.display(),
                                new.lines().count().max(1),
                                match old {
                                    Some(old) =>
                                        format!("(was {} lines)", old.lines().count().max(1)),
                                    None => "(new)".to_string(),
                                }
                            ));
                            report.push(render_change(old.as_deref(), new));
                        }
                        (_, None) => {
                            target.remove()
                                .map_err(|e| anyhow!("Could not delete {path:?}: {e}"))?;
                            crate::file_seen::forget(&ctx.session_id, path);
                            report.push(format!("Deleted {}", path.display()));
                        }
                    }
                }
                Ok(crate::edit_checks::append(&ctx, report.join("\n")).await)
            })
        }),
    }
}

fn resolve(ctx: &ToolCtx, raw: &str) -> PathBuf {
    crate::fs::resolve_against_cwd(ctx, crate::fs::expand_tilde(raw))
}
