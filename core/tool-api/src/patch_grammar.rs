//! The `*** Begin Patch` grammar, shared by `apply_patch` and the registry's pre-approval
//! freshness check (`file_seen::check_call`). Pure: no filesystem, no tool.

/// One file's worth of instructions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// Replace hunks in an existing file.
    Update { path: String, hunks: Vec<Hunk> },
    /// Create a file (it must **not** exist — "add" that silently overwrites is a trap).
    Add { path: String, lines: Vec<String> },
    /// Remove a file.
    Delete { path: String },
}

/// One hunk: the lines as the patch spells them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// The text after `@@`, if any. Kept for the error message ("which hunk failed") — matching
    /// is by line sequence, so a wrong hint can never move a hunk somewhere it does not belong.
    pub hint: String,
    pub lines: Vec<PatchLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchLine {
    Context(String),
    Remove(String),
    Add(String),
}

/// Parse the `*** Begin Patch` format.
///
/// Unknown section headers are refused rather than ignored: silently dropping a `*** Move to:`
/// would apply the rest of the patch and quietly not move anything.
pub fn parse(text: &str) -> Result<Vec<Op>, String> {
    let mut ops: Vec<Op> = Vec::new();
    let mut lines = text.lines().peekable();
    let mut started = false;

    for line in lines.by_ref() {
        if line.trim() == "*** Begin Patch" {
            started = true;
            break;
        }
    }
    if !started {
        return Err(
            "No `*** Begin Patch` found — a patch must start at that line (there may be other text around it).".into(),
        );
    }

    enum Section {
        Update { path: String, hunks: Vec<Hunk> },
        Add { path: String, lines: Vec<String> },
        Delete { path: String },
    }
    let mut section: Option<Section> = None;
    let mut ended = false;

    fn flush(section: Option<Section>, ops: &mut Vec<Op>) -> Result<(), String> {
        match section {
            None => Ok(()),
            Some(Section::Update { path, hunks }) => {
                if hunks.is_empty() {
                    return Err(format!("`*** Update File: {path}` has no hunk after it."));
                }
                ops.push(Op::Update { path, hunks });
                Ok(())
            }
            Some(Section::Add { path, lines }) => {
                ops.push(Op::Add { path, lines });
                Ok(())
            }
            Some(Section::Delete { path }) => {
                ops.push(Op::Delete { path });
                Ok(())
            }
        }
    }

    for line in lines {
        if line.trim() == "*** End Patch" {
            ended = true;
            break;
        }
        if let Some(path) = line.strip_prefix("*** Update File:") {
            flush(section.take(), &mut ops)?;
            section = Some(Section::Update {
                path: path.trim().to_string(),
                hunks: Vec::new(),
            });
            continue;
        }
        if let Some(path) = line.strip_prefix("*** Add File:") {
            flush(section.take(), &mut ops)?;
            section = Some(Section::Add {
                path: path.trim().to_string(),
                lines: Vec::new(),
            });
            continue;
        }
        if let Some(path) = line.strip_prefix("*** Delete File:") {
            flush(section.take(), &mut ops)?;
            section = Some(Section::Delete {
                path: path.trim().to_string(),
            });
            continue;
        }
        if line.starts_with("*** ") {
            return Err(format!(
                "Unknown directive: `{line}`. Only Update / Add / Delete File are supported (Move is not implemented — better to refuse than to pretend it moved)."
            ));
        }

        match section.as_mut() {
            None => {
                return Err(format!(
                    "This line appears before any file section: `{line}`. It has to sit under a heading like `*** Update File:`."
                ));
            }
            Some(Section::Add { lines, .. }) => {
                let Some(content) = line.strip_prefix('+') else {
                    return Err(format!(
                        "Every line in a `*** Add File:` section must start with `+`; this one does not: `{line}`."
                    ));
                };
                lines.push(content.to_string());
            }
            Some(Section::Delete { .. }) => {
                if !line.trim().is_empty() {
                    return Err(format!(
                        "A `*** Delete File:` section must not contain content: `{line}`."
                    ));
                }
            }
            Some(Section::Update { hunks, .. }) => {
                if let Some(hint) = line.strip_prefix("@@") {
                    hunks.push(Hunk {
                        hint: hint.trim().trim_end_matches("@@").trim().to_string(),
                        lines: Vec::new(),
                    });
                    continue;
                }
                if line.starts_with('\\') {
                    continue;
                }
                let parsed = if let Some(text) = line.strip_prefix('+') {
                    PatchLine::Add(text.to_string())
                } else if let Some(text) = line.strip_prefix('-') {
                    PatchLine::Remove(text.to_string())
                } else if let Some(text) = line.strip_prefix(' ') {
                    PatchLine::Context(text.to_string())
                } else if line.is_empty() {
                    PatchLine::Context(String::new())
                } else {
                    return Err(format!(
                        "Every line in a hunk must start with ` `, `-` or `+`; this one does not: `{line}`."
                    ));
                };
                let Some(hunk) = hunks.last_mut() else {
                    return Err(format!(
                        "Content appears before the first `@@`: `{line}`. Every hunk starts with `@@`."
                    ));
                };
                hunk.lines.push(parsed);
            }
        }
    }

    if !ended {
        return Err("The patch has no `*** End Patch` — refusing to apply half a patch.".into());
    }
    flush(section.take(), &mut ops)?;
    if ops.is_empty() {
        return Err("The patch has no file section at all.".into());
    }
    Ok(ops)
}
