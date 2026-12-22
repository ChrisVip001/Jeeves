//! Process and output primitives shared by the host shell and its hooks.
pub mod desktop;
mod shell;
pub use shell::run_piped;

use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;

const LIMIT: usize = 24_000;
const EDGE: usize = LIMIT / 2;
const DIAGNOSTIC: u64 = 2048;

/// Keep the public in-memory preview usable without a backing file.
pub fn preview_output(output: &str, log_path: &Path) -> String {
    preview_log(
        &mut io::Cursor::new(output.as_bytes()),
        log_path,
        usize::MAX,
        false,
        None,
    )
    .expect("in-memory preview")
}

/// Project a seekable, completed log. Always keep the raw file and include
/// its reference if the receipt changed or may need folding in a later turn.
pub fn preview_log(
    log: &mut (impl Read + Seek),
    path: &Path,
    inline_chars: usize,
    compact: bool,
    stderr: Option<Range<u64>>,
) -> io::Result<String> {
    let len = log.seek(SeekFrom::End(0))?;
    log.rewind()?;
    let whole = len <= LIMIT as u64;
    let mut bytes = vec![0; if whole { len as usize } else { LIMIT }];
    if whole {
        log.read_exact(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        if text.len() <= LIMIT && text.chars().count() <= inline_chars {
            return Ok(text.into_owned());
        }
        if text.len() <= LIMIT {
            return Ok(format!("full log: {}\n{text}", path.display()));
        }
    } else {
        log.read_exact(&mut bytes[..EDGE])?;
        log.seek(SeekFrom::End(-(EDGE as i64)))?;
        log.read_exact(&mut bytes[EDGE..])?;
    }

    // A replacement character can expand a malformed byte threefold.
    let edge = if bytes.len() <= LIMIT && whole
        || String::from_utf8_lossy(&bytes[..EDGE]).len() > EDGE + 3
        || String::from_utf8_lossy(&bytes[bytes.len() - EDGE..]).len() > EDGE + 3
    {
        EDGE / 3
    } else {
        EDGE
    };
    let head = &bytes[..edge];
    let tail = &bytes[bytes.len() - edge..];
    // Align to complete lines without trimming either edge by more
    // than the original gap. Keep at least 1 KiB on each side.
    let (mut a, mut b) = if compact {
        let trim = (len - 2 * edge as u64).min((edge - 1024) as u64) as usize;
        (
            head.iter()
                .rposition(|&x| x == b'\n')
                .map_or(edge, |i| (i + 1).max(edge - trim)),
            tail.iter()
                .position(|&x| x == b'\n')
                .map_or(0, |i| (i + 1).min(trim)),
        )
    } else {
        (edge, 0)
    };
    if let Err(err) = std::str::from_utf8(&head[..a])
        && err.error_len().is_none()
    {
        a = err.valid_up_to();
    }
    while b < edge && tail[b] & 0xc0 == 0x80 {
        b += 1;
    }
    // Keep a short stderr block in one piece even if a pipe read put it
    // across either cut. The byte range comes from the merged log writer.
    let cut = len - (edge - b) as u64;
    if let Some(r) = &stderr
        && r.end <= len
        && r.start < cut
        && r.end > a as u64
        && r.end.saturating_sub(r.start) <= DIAGNOSTIC
    {
        a = r.start.min(a as u64) as usize;
        b = edge - (len - cut.max(r.end)) as usize;
    }
    let end = len - (edge - b) as u64;
    let mut preview = format!(
        "full log: {}\n{}\n… [output truncated at byte {a}, gap {} bytes, total {len}] …\n",
        path.display(),
        String::from_utf8_lossy(&head[..a]),
        end - a as u64
    );
    if let Some(r) = stderr.filter(|r| r.start < end && r.end > a as u64) {
        let stop = r.end.min(end);
        let start = r.start.max(a as u64).max(stop.saturating_sub(DIAGNOSTIC));
        if start < stop {
            let mut diagnostic = vec![0; (stop - start) as usize];
            log.seek(SeekFrom::Start(start))?;
            log.read_exact(&mut diagnostic)?;
            let skip = diagnostic
                .iter()
                .take(3)
                .take_while(|&&b| b & 0xc0 == 0x80)
                .count();
            preview.push_str(&format!(
                "[stderr at byte {}]\n{}\n",
                start + skip as u64,
                String::from_utf8_lossy(&diagnostic[skip..])
            ));
        }
    }
    preview.push_str(&String::from_utf8_lossy(&tail[b..]));
    Ok(preview)
}

#[cfg(test)]
mod preview_tests {
    use super::*;

    fn view(raw: &[u8], compact: bool, stderr: Option<Range<u64>>) -> String {
        preview_log(
            &mut io::Cursor::new(raw),
            Path::new("raw.log"),
            1600,
            compact,
            stderr,
        )
        .unwrap()
    }

    #[test]
    fn edge_cuts_align_utf8_and_do_not_expand_binary_output_without_bound() {
        for n in [
            0,
            1,
            1599,
            1600,
            1601,
            8001,
            LIMIT - 1,
            LIMIT,
            LIMIT + 1,
            2 * LIMIT,
            2 * LIMIT + 1,
            500_000,
        ] {
            for compact in [true, false] {
                let mut raw = "中🙂".repeat(n / 7);
                raw.push_str(&"X".repeat(n % 7));
                let actual = view(raw.as_bytes(), compact, None);
                assert!(!actual.contains('\u{fffd}'));
                if n <= LIMIT {
                    assert!(actual.ends_with(&raw));
                    assert_eq!(actual.starts_with("full log:"), raw.chars().count() > 1600);
                } else {
                    assert!(actual.contains(&format!("total {n}]")));
                    assert!(actual.ends_with(&raw[raw.ceil_char_boundary(n - 128)..]));
                }
                assert!(view(&vec![0xff; n], compact, None).len() < LIMIT + 256);
            }
        }
    }

    #[test]
    fn a_single_long_line_keeps_both_full_edges() {
        let raw = format!("{}gap{}", "a".repeat(EDGE), "b".repeat(EDGE));
        let preview = view(raw.as_bytes(), true, None);
        assert!(preview.contains("gap 3 bytes"));
        assert!(preview.contains(&"a".repeat(EDGE)) && preview.ends_with(&"b".repeat(EDGE)));
        let wrapped = format!("a\n{}\nb", "x".repeat(LIMIT - 3));
        assert!(view(wrapped.as_bytes(), true, None).contains("gap 3 bytes"));
    }

    #[test]
    fn stderr_is_sampled_only_if_the_edges_do_not_already_show_it() {
        for pos in [0, 10_000, 11_999, 32_000, 48_004, 60_000] {
            let raw = format!("{}warning{}", "x".repeat(pos), "y".repeat(60_000 - pos));
            let sample = view(raw.as_bytes(), false, Some(pos as u64..pos as u64 + 7));
            assert_eq!(sample.matches("warning").count(), 1);
            assert_eq!(
                sample.contains("[stderr at byte"),
                (11_994..48_007).contains(&pos)
            );
        }
    }

    #[test]
    fn sampled_utf8_diagnostic_begins_on_a_character_boundary() {
        let raw = format!(
            "{}{}{}",
            "a".repeat(17_000),
            "诊断".repeat(650),
            "b".repeat(17_000)
        );
        let output = view(raw.as_bytes(), true, Some(17_000..20_900));
        assert!(output.contains("诊断") && !output.contains('\u{fffd}'));
    }

    #[test]
    fn unicode_preview_does_not_duplicate_overlapping_edges() {
        let raw = "中🙂".repeat(3600);
        let result = super::preview_output(&raw, std::path::Path::new("a.log"));
        assert!(result.len() < raw.len());
        assert!(result.starts_with("full log: a.log\n"));
        assert!(!result.contains('\u{fffd}'));
        assert!(result.matches('中').count() <= 3600);
    }
}
