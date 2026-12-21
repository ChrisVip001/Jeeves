//! Process and output primitives shared by the host shell and its hooks.
mod shell;
pub use shell::run_piped;

use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;

const LIMIT: usize = 24_000;
const EDGE: usize = LIMIT / 2;
const DIAGNOSTIC: u64 = 2048;
const MIN_SAVING: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Preview {
    Plain,
    Compact,
    Failure,
}

/// Keep the public in-memory preview usable without a backing file.
pub fn preview_output(output: &str, log_path: &Path) -> String {
    preview_log(
        &mut io::Cursor::new(output.as_bytes()),
        log_path,
        usize::MAX,
        Preview::Plain,
        None,
    )
    .expect("in-memory preview")
}

/// Recognize only a uniform path:line:text listing. When factoring paths
/// alone is insufficient, retain every line number between the two original
/// excerpts. If even that would not fit, fall back to the normal preview.
fn grouped_hits(text: &str, extra_text: Option<usize>) -> Option<String> {
    let mut view = String::from(if extra_text.is_some() {
        "[matches grouped by path; @ lists line numbers without text]\n"
    } else {
        "[matches grouped by path]\n"
    });
    let mut previous = "";
    let mut numbers = false;
    let mut offset = 0;
    let mut spent = 0;
    for line in text.split_inclusive('\n') {
        let (path, hit) = line.split_once(':')?;
        let (number, _) = hit.split_once(':')?;
        if !path.contains(['/', '.'])
            || path.chars().any(|c| c.is_whitespace() || c.is_control())
            || number.is_empty()
            || !number.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        offset += line.len();
        let middle = extra_text.is_some_and(|budget| {
            if offset - line.len() < EDGE || offset > text.len() - EDGE {
                return false;
            }
            // All locations and both original excerpts already fit. Spread
            // spare bytes across the middle instead of spending them at the
            // first path. A new run of omitted numbers may need another "@ ".
            let cost = hit.len() - number.len() + 2;
            let allowance = budget * (offset - EDGE) / (text.len() - LIMIT);
            if spent + cost <= allowance {
                spent += cost;
                false
            } else {
                true
            }
        });
        if numbers && (path != previous || !middle) {
            view.push('\n');
            numbers = false;
        }
        if path != previous {
            view.push_str(path);
            view.push_str(":\n");
            previous = path;
        }
        if middle {
            view.push_str(if numbers { "," } else { "@ " });
            view.push_str(number);
            numbers = true;
        } else {
            view.push_str(hit);
        }
        if view.len() > LIMIT {
            return None;
        }
    }
    (view.len() + MIN_SAVING < text.len()).then_some(view)
}

/// Project a seekable, completed log. Always keep the raw file and include
/// its reference if the receipt changed or may need folding in a later turn.
pub fn preview_log(
    log: &mut (impl Read + Seek),
    path: &Path,
    inline_chars: usize,
    mode: Preview,
    stderr: Option<Range<u64>>,
) -> io::Result<String> {
    let compact = mode == Preview::Compact;
    let len = log.seek(SeekFrom::End(0))?;
    log.rewind()?;
    // Try a lossless listing first, even when the original exceeds one preview.
    // For larger logs only read the two edges and an optional diagnostic.
    let listing = compact && stderr.is_none();
    let whole = len <= if listing { 8 * LIMIT } else { LIMIT } as u64;
    let mut bytes = vec![0; if whole { len as usize } else { LIMIT }];
    if whole {
        log.read_exact(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        let inline = text.len() <= LIMIT && text.chars().count() <= inline_chars;
        if listing
            && text.len() > MIN_SAVING
            && let std::borrow::Cow::Borrowed(text) = text
            && let Some(grouped) = grouped_hits(text, None).or_else(|| {
                if text.len() <= LIMIT {
                    return None;
                }
                let indexed = grouped_hits(text, Some(0))?;
                let spare = LIMIT - indexed.len();
                grouped_hits(text, Some(spare)).or(Some(indexed))
            })
        {
            // Small results otherwise need no header. Include its full cost.
            let projected = format!("full log: {}\n{grouped}", path.display());
            if !inline || projected.len() + MIN_SAVING < text.len() {
                return Ok(projected);
            }
        }
        if inline {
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
    } else if mode == Preview::Failure {
        // Runners may report failures only on stdout. Sample one line and
        // its context from a bounded gap, never infer a verdict from text.
        let size = (end - a as u64).min(8 * LIMIT as u64) as usize;
        let mut gap = vec![0; size];
        log.seek(SeekFrom::Start(a as u64))?;
        log.read_exact(&mut gap)?;
        let mut offset = 0;
        for line in gap.split_inclusive(|&b| b == b'\n') {
            let prefix = String::from_utf8_lossy(&line[..line.len().min(256)]).to_ascii_lowercase();
            if [
                "error:",
                "error[",
                "failed",
                "fail:",
                "traceback ",
                "panicked at",
                "exception:",
            ]
            .iter()
            .any(|marker| prefix.contains(marker))
            {
                let stop = (offset + DIAGNOSTIC as usize).min(size);
                let excerpt = String::from_utf8_lossy(&gap[offset..stop]);
                preview.push_str(&format!("[output at byte {}]\n{excerpt}\n", a + offset));
                break;
            }
            offset += line.len();
        }
    }
    preview.push_str(&String::from_utf8_lossy(&tail[b..]));
    Ok(preview)
}

#[cfg(test)]
mod preview_tests {
    use super::*;

    #[test]
    fn middle_failure_is_visible_without_reading_an_unbounded_log() {
        let raw = format!(
            "{}\nAssertionError: different values\n{}",
            "a".repeat(LIMIT),
            "z".repeat(LIMIT)
        );
        let mut log = io::Cursor::new(raw.as_bytes());
        let view = preview_log(&mut log, Path::new("raw"), 100, Preview::Failure, None).unwrap();
        assert!(view.contains("[output at byte 24001]\nAssertionError: different values"));
        assert!(view.len() < LIMIT + 2400);
        assert!(!preview_output(&raw, Path::new("raw")).contains("AssertionError"));
        assert_eq!(log.into_inner(), raw.as_bytes());
    }

    #[test]
    fn failed_output_prefers_stderr_and_bounds_the_fallback_scan() {
        let head = "x".repeat(LIMIT);
        let raw = format!("{head}\nerror: stdout\nstderr only\n{head}");
        let start = raw.find("stderr only").unwrap() as u64;
        let mut log = io::Cursor::new(raw.as_bytes());
        let view = preview_log(
            &mut log,
            Path::new("raw"),
            100,
            Preview::Failure,
            Some(start..start + 11),
        )
        .unwrap();
        assert!(view.contains("stderr only") && !view.contains("error: stdout"));

        let raw = format!("{}\nerror: beyond scan\n{head}", head.repeat(10));
        let mut log = io::Cursor::new(raw.as_bytes());
        let view = preview_log(&mut log, Path::new("raw"), 100, Preview::Failure, None).unwrap();
        assert!(!view.contains("beyond scan"));
        assert_eq!(log.position(), (EDGE + 8 * LIMIT) as u64);
    }

    fn view(raw: &[u8], compact: bool, stderr: Option<Range<u64>>) -> String {
        preview_log(
            &mut io::Cursor::new(raw),
            Path::new("raw.log"),
            1600,
            if compact {
                Preview::Compact
            } else {
                Preview::Plain
            },
            stderr,
        )
        .unwrap()
    }

    #[test]
    fn only_whole_uniform_search_results_are_grouped_in_original_order() {
        let listing = ["a/b.py", "c/d.py", "a/b.py"]
            .map(|name| {
                (1..=40)
                    .map(|n| format!("{name}:{n}:  x: '中'  \n"))
                    .collect::<String>()
            })
            .concat();
        let grouped = view(listing.as_bytes(), true, None);
        let mut path = "";
        let mut restored = String::new();
        for s in grouped.split_inclusive('\n').skip(2) {
            if s.starts_with(['a', 'c']) {
                path = s.strip_suffix('\n').unwrap();
            } else {
                restored.push_str(path);
                restored.push_str(s);
            }
        }
        assert_eq!(restored, listing);
        assert!(grouped.len() < listing.len());
        for text in [
            format!("{listing}extra\n"),
            listing.replace("b.py:1:", "b.py:?:"),
        ] {
            assert!(view(text.as_bytes(), true, None).ends_with(&text));
        }
        assert!(view(listing.as_bytes(), false, None).ends_with(&listing));
        assert!(view(listing.as_bytes(), true, Some(0..2)).ends_with(&listing));
    }

    #[test]
    fn an_inline_listing_must_save_space_including_its_log_reference() {
        let path = "src/many/identical/paths/for/the/same/module.py";
        let listing = (1..=16)
            .map(|n| format!("{path}:{n}:   value = {n}:中文\n"))
            .collect::<String>();
        assert!(listing.len() < 1600);
        let grouped = view(listing.as_bytes(), true, None);
        assert!(grouped.len() + 256 < listing.len());
        let mut lines = grouped.split_inclusive('\n');
        assert_eq!(lines.next(), Some("full log: raw.log\n"));
        assert_eq!(lines.next(), Some("[matches grouped by path]\n"));
        let prefix = lines.next().unwrap().trim_end();
        assert_eq!(
            lines.map(|s| format!("{prefix}{s}")).collect::<String>(),
            listing
        );
        assert_eq!(view(listing.as_bytes(), false, None), listing);
        assert_eq!(view(listing.as_bytes(), true, Some(0..2)), listing);
        let reference = "a".repeat(500);
        let long = preview_log(
            &mut io::Cursor::new(listing.as_bytes()),
            Path::new(&reference),
            1600,
            Preview::Compact,
            None,
        )
        .unwrap();
        assert_eq!(long, listing);
    }

    #[test]
    fn oversized_listings_keep_the_outer_text_and_every_location_in_sequence() {
        let raw = (1..=1200)
            .map(|n| format!("src/many/identical/paths.rs:{n}:    test_{n}();\n"))
            .collect::<String>();
        let actual = view(raw.as_bytes(), true, None);
        assert!(actual.len() < LIMIT + 128 && actual.contains("@ "));
        let old = grouped_hits(&raw, Some(0)).unwrap();
        assert!(actual.matches("test_").count() > old.matches("test_").count());
        assert!((550..650).any(|n| actual.contains(&format!("test_{n}();"))));
        let mut numbers = Vec::new();
        for line in actual.lines().skip(3) {
            if let Some(middle) = line.strip_prefix("@ ") {
                numbers.extend(middle.split(',').map(|s| s.parse::<usize>().unwrap()));
            } else {
                numbers.push(line.split_once(':').unwrap().0.parse().unwrap());
            }
        }
        assert_eq!(numbers, (1..=1200).collect::<Vec<_>>());
        assert!(actual.contains("test_1();") && actual.contains("test_1200();"));
        assert!(!view(raw.as_bytes(), false, None).contains("@ "));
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
