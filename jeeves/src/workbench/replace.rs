//! A native shell command. Only the caller chooses replacements and follow-up checks.
use super::snapshot::{FileVersion, MAX_FILE_BYTES};
use std::fmt::Write;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const USAGE: &str = "usage: jeeves replace FILE OLD NEW [OLD NEW ...] (one relative UTF-8 file, unique non-overlapping literals)";

pub fn replace_text(args: &[String]) -> Result<i32, String> {
    let [path, pairs @ ..] = args else {
        return Err(USAGE.into());
    };
    let (pairs, []) = pairs.as_chunks::<2>() else {
        return Err(USAGE.into());
    };
    if pairs.is_empty() {
        return Err(USAGE.into());
    }
    let path = path.strip_prefix("./").unwrap_or(path);
    let root = Path::new(".");
    let meta = FileVersion::metadata(root, path)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("{path}: file not found"))?;
    if meta.nlink() != 1 || meta.len() > MAX_FILE_BYTES || meta.permissions().readonly() {
        return Err(format!(
            "{path}: expected a writable regular file up to 1 MiB without hard links"
        ));
    }
    let before = FileVersion::read(root, path).map_err(|e| e.to_string())?;
    let file = before.as_ref().ok_or("file disappeared")?;
    let text = std::str::from_utf8(&file.bytes).map_err(|_| "not UTF-8")?;
    let (updated, receipt) =
        plan(text, pairs).map_err(|why| format!("{path}: {why}. No changes written."))?;
    let after = FileVersion {
        bytes: updated.into_bytes(),
        executable: file.executable,
    };
    FileVersion::replace(root, path, &before, &Some(after)).map_err(|e| e.to_string())?;
    print!("{path}\n{receipt}");
    Ok(0)
}

fn plan(text: &str, pairs: &[[String; 2]]) -> Result<(String, String), String> {
    if text.contains('\0') {
        return Err("binary input".into());
    }
    // Check every pair against the same original so inserted text cannot match a later edit.
    let mut edits = Vec::new();
    for (index, [old, new]) in pairs.iter().enumerate() {
        let number = index + 1;
        if old.is_empty() || old == new {
            return Err(format!(
                "pair {number}: empty match or unchanged replacement"
            ));
        }
        let start = text.find(old).ok_or_else(|| {
            let needle = old
                .lines()
                .map(str::trim)
                .max_by_key(|s| s.len())
                .unwrap_or("");
            let mut error = format!("pair {number}: no exact match");
            if !needle.is_empty() {
                for (i, line) in text
                    .lines()
                    .enumerate()
                    .filter(|(_, s)| s.len() <= 240 && s.contains(needle))
                    .take(2)
                {
                    write!(error, "\nline {}: {line:?}", i + 1).unwrap();
                }
            }
            error
        })?;
        // rfind also catches overlapping occurrences such as 'aa' in 'aaa'.
        if let Some(last) = text.rfind(old).filter(|&last| last != start) {
            let first = text[..start].matches('\n').count() + 1;
            let last = first + text[start..last].matches('\n').count();
            return Err(format!(
                "pair {number}: multiple matches (first line {first}, last line {last}), include more surrounding text"
            ));
        }
        edits.push((start, old, new));
    }
    edits.sort_unstable_by_key(|edit| edit.0);
    let mut out = String::new();
    let mut receipt = String::new();
    let (mut from, mut line) = (0, 1);
    for (start, old, new) in edits {
        if start < from {
            return Err("overlapping replacements".into());
        }
        let unchanged = &text[from..start];
        out.push_str(unchanged);
        line += unchanged.matches('\n').count();
        // A single inline substitution alone can hide the surrounding expression.
        // Only show complete lines if no other edit can change that same line.
        let left = unchanged
            .rsplit_once('\n')
            .map_or(unchanged, |(_, tail)| tail);
        let rest = &text[start + old.len()..];
        let right = rest.split_once('\n').map_or(rest, |(head, _)| head);
        if pairs.len() == 1
            && !old.contains('\n')
            && !new.contains('\n')
            && left.len() + right.len() <= 240
        {
            record_change(
                &mut receipt,
                line,
                &format!("{left}{old}{right}"),
                &format!("{left}{new}{right}"),
            );
        } else {
            record_change(&mut receipt, line, old, new);
        }
        out.push_str(new);
        line += new.matches('\n').count();
        from = start + old.len();
    }
    out.push_str(&text[from..]);
    if out == text || out.len() as u64 > MAX_FILE_BYTES {
        return Err("unchanged result or output over 1 MiB".into());
    }
    Ok((out, receipt))
}

// Context used to disambiguate the edit need not be sent back to the model.
// Compare complete lines, preserving whitespace and final newlines.
fn record_change(receipt: &mut String, mut line: usize, mut old: &str, mut new: &str) {
    while let Some((first, rest)) = old.split_once('\n')
        && let Some(tail) = new.strip_prefix(first).and_then(|s| s.strip_prefix('\n'))
    {
        old = rest;
        new = tail;
        line += 1;
    }
    let common = old
        .split_inclusive('\n')
        .rev()
        .zip(new.split_inclusive('\n').rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len())
        .sum::<usize>();
    let old = &old[..old.len() - common];
    let new = &new[..new.len() - common];
    writeln!(receipt, "line {line}: {old:?} -> {new:?}").unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_edit_and_failed_context_show_the_actual_line() {
        let text = "header\n    return old()\nfooter";
        let (_, receipt) = plan(text, &[["old".into(), "new".into()]]).unwrap();
        assert_eq!(
            receipt,
            "line 2: \"    return old()\" -> \"    return new()\"\n"
        );
        let error = plan(text, &[["  return old()\nwrong".into(), "new".into()]]).unwrap_err();
        assert!(error.contains("line 2: \"    return old()\""));
    }

    #[test]
    fn multiple_edits_use_original_offsets_and_report_result_lines() {
        let edits = [["γ", ""], ["α", "γ\nδ"]].map(|pair| pair.map(String::from));
        let (out, receipt) = plan("α\nβ\nγ", &edits).unwrap();
        assert_eq!(out, "γ\nδ\nβ\n");
        assert_eq!(
            receipt,
            "line 1: \"α\" -> \"γ\\nδ\"\nline 4: \"γ\" -> \"\"\n"
        );
    }

    #[test]
    fn matching_context_is_not_echoed_as_a_change() {
        let old = "heading\n  first\n  end\n";
        let new = "heading\n  first\n  inserted\n  end\n";
        let (out, receipt) = plan(old, &[[old.into(), new.into()]]).unwrap();
        assert_eq!(out, new);
        assert_eq!(receipt, "line 3: \"\" -> \"  inserted\\n\"\n");
    }

    #[test]
    fn reject_ambiguous_overlapping_stale_and_noop_edits() {
        for pairs in [
            [["aa", "A"], ["b", "B"]],
            [["aaa", "A"], ["ab", "B"]],
            [["aaa", "A"], ["A", "B"]],
            [["aaa", "aaa"], ["b", "B"]],
            [["aaa", "aa"], ["b", "ab"]],
        ] {
            assert!(plan("aaab", &pairs.map(|pair| pair.map(String::from))).is_err());
        }
    }
}
