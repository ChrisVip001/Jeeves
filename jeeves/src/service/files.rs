use super::*;
use crate::codec::percent_decode;

pub(super) fn resolve_linked(cwd: &Path, raw: &str) -> Result<PathBuf, String> {
    if raw.trim().is_empty() || raw.len() > 4096 || raw.chars().any(|ch| (ch as u32) < 32) {
        return Err("That is not a local file path.".to_owned());
    }
    let raw = raw.strip_prefix("file://").unwrap_or(raw);
    let candidate = PathBuf::from(raw);
    let joined = if candidate.is_absolute() {
        candidate
    } else {
        cwd.join(candidate)
    };
    let root = cwd
        .canonicalize()
        .map_err(|_| "The working folder is not available.".to_owned())?;
    let resolved = joined
        .canonicalize()
        .map_err(|_| "That file could not be found.".to_owned())?;
    if !resolved.starts_with(&root) {
        return Err("That path is outside this working folder.".to_owned());
    }
    if !resolved.is_file() {
        return Err("That path is not a regular file.".to_owned());
    }
    Ok(resolved)
}

struct PreviewHub {
    port: u16,
    grants: Arc<Mutex<HashMap<String, PathBuf>>>,
}

static PREVIEW_HUB: OnceLock<Option<PreviewHub>> = OnceLock::new();

fn preview_hub() -> Option<&'static PreviewHub> {
    PREVIEW_HUB
        .get_or_init(|| {
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).ok()?;
            let port = listener.local_addr().ok()?.port();
            let grants = Arc::new(Mutex::new(HashMap::<String, PathBuf>::new()));
            let thread_grants = grants.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let grants = thread_grants.clone();
                    std::thread::spawn(move || serve_preview(stream, grants, port));
                }
            });
            Some(PreviewHub { port, grants })
        })
        .as_ref()
}

fn preview_content_type(path: &Path) -> Option<&'static str> {
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_lowercase();
    Some(match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "png" => "image/png",
        "bmp" => "image/bmp",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        _ => return None,
    })
}

pub(super) fn preview_url(path: &Path) -> Option<String> {
    let hub = preview_hub()?;
    let root = path.parent()?.canonicalize().ok()?;
    let name = path.file_name()?.to_string_lossy().into_owned();
    let mut grants = hub.grants.lock().ok()?;
    let existing = grants
        .iter()
        .find(|(_, value)| **value == root)
        .map(|(key, _)| key.clone());
    let grant = existing.unwrap_or_else(|| {
        let key = random_token();
        if grants.len() >= 128 {
            grants.clear();
        }
        grants.insert(key.clone(), root.clone());
        key
    });
    drop(grants);
    Some(format!(
        "http://127.0.0.1:{}/{grant}/{}",
        hub.port,
        crate::codec::percent_encode(&name)
    ))
}

fn serve_preview(
    mut stream: std::net::TcpStream,
    grants: Arc<Mutex<HashMap<String, PathBuf>>>,
    port: u16,
) {
    use std::io::{Read as _, Write as _};
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buffer = [0u8; 8192];
    let Ok(read) = stream.read(&mut buffer) else {
        return;
    };
    let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
    let mut lines = request.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");
    let host_ok = lines.any(|line| {
        line.to_ascii_lowercase().starts_with("host:")
            && line
                .split_once(':')
                .map(|(_, value)| value.trim() == format!("127.0.0.1:{port}"))
                .unwrap_or(false)
    });
    let send = |stream: &mut std::net::TcpStream,
                status: &str,
                kind: &str,
                body: &[u8],
                csp: &str| {
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nAccess-Control-Allow-Origin: *\r\nContent-Security-Policy: {csp}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
    };
    if !host_ok || method != "GET" {
        send(
            &mut stream,
            "403 Forbidden",
            "text/plain; charset=utf-8",
            b"Not a local preview address.\n",
            "sandbox",
        );
        return;
    }
    let path_part = target.split('?').next().unwrap_or("/");
    let decoded = percent_decode(path_part.trim_start_matches('/'));
    let segments: Vec<&str> = decoded.split('/').collect();
    if segments.len() < 2 {
        send(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"Preview file not found.\n",
            "sandbox",
        );
        return;
    }
    let grant = segments[0];
    let relative = &segments[1..];
    if relative.iter().any(|segment| {
        segment.is_empty()
            || segment.starts_with('.')
            || segment.contains('\\')
            || segment.chars().any(|ch| (ch as u32) < 32)
    }) {
        send(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"Preview file not found.\n",
            "sandbox",
        );
        return;
    }
    let root = grants.lock().ok().and_then(|map| map.get(grant).cloned());
    let Some(root) = root else {
        send(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"Preview file not found.\n",
            "sandbox",
        );
        return;
    };
    let Some(kind) = relative
        .last()
        .and_then(|name| preview_content_type(Path::new(name)))
    else {
        send(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"Preview file not found.\n",
            "sandbox",
        );
        return;
    };
    let mut path = root.clone();
    for segment in relative {
        path.push(segment);
    }
    let Ok(canonical) = path.canonicalize() else {
        send(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"Preview file not found.\n",
            "sandbox",
        );
        return;
    };
    if !canonical.starts_with(&root) || !canonical.is_file() {
        send(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"Preview file not found.\n",
            "sandbox",
        );
        return;
    }
    let Ok(meta) = std::fs::metadata(&canonical) else {
        return;
    };
    if meta.len() > 30_000_000 {
        send(
            &mut stream,
            "413 Payload Too Large",
            "text/plain; charset=utf-8",
            b"This preview asset is too large.\n",
            "sandbox",
        );
        return;
    }
    let Ok(body) = std::fs::read(&canonical) else {
        return;
    };
    let source = format!("http://127.0.0.1:{port}/{grant}/");
    let csp = format!(
        "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' {source}; style-src 'unsafe-inline' {source}; img-src data: blob: {source}; font-src data: {source}; media-src {source}; connect-src {source}; base-uri 'none'; form-action 'none'; object-src 'none'"
    );
    send(&mut stream, "200 OK", kind, &body, &csp);
}

fn zip_entry(path: &Path, entry: &str) -> Option<Vec<u8>> {
    let output = Command::new("unzip")
        .arg("-p")
        .arg(path)
        .arg(entry)
        .output()
        .ok()?;
    if output.status.success() && !output.stdout.is_empty() && output.stdout.len() <= 4_000_000 {
        return Some(output.stdout);
    }
    let output = Command::new("bsdtar")
        .arg("-xOf")
        .arg(path)
        .arg(entry)
        .output()
        .ok()?;
    if output.status.success() && !output.stdout.is_empty() && output.stdout.len() <= 4_000_000 {
        Some(output.stdout)
    } else {
        None
    }
}

fn zip_entries(path: &Path) -> Vec<String> {
    let output = Command::new("unzip").args(["-Z1"]).arg(path).output().ok();
    output
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter(|line| !line.trim().is_empty())
                .take(2000)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn decode_xml_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let Some(end) = tail.find(';').filter(|end| *end <= 12) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some("&".to_owned()),
            "lt" => Some("<".to_owned()),
            "gt" => Some(">".to_owned()),
            "quot" => Some("\"".to_owned()),
            "apos" => Some("'".to_owned()),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
                    .map(|ch| ch.to_string())
            }
            _ if entity.starts_with('#') => entity[1..]
                .parse::<u32>()
                .ok()
                .and_then(char::from_u32)
                .map(|ch| ch.to_string()),
            _ => None,
        };
        if let Some(decoded) = decoded {
            out.push_str(&decoded);
        } else {
            out.push_str(&tail[..=end]);
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

fn xml_text(xml: &str, paragraph_tags: &[&str]) -> String {
    let mut out = String::new();
    let bytes = xml.as_bytes();
    let mut index = 0usize;
    while index < xml.len() {
        if bytes[index] == b'<' {
            let Some(rel) = xml[index..].find('>') else {
                break;
            };
            let tag = &xml[index + 1..index + rel];
            let name = tag
                .trim_start_matches('/')
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches('/');
            if tag.starts_with('/') && paragraph_tags.contains(&name) {
                out.push('\n');
            } else if name == "w:tab" {
                out.push('\t');
            } else if name == "w:br" || name == "a:br" {
                out.push('\n');
            }
            index += rel + 1;
        } else {
            let Some(rel) = xml[index..].find('<') else {
                out.push_str(&decode_xml_entities(&xml[index..]));
                break;
            };
            out.push_str(&decode_xml_entities(&xml[index..index + rel]));
            index += rel;
        }
    }
    let lines: Vec<&str> = out
        .lines()
        .map(|line| line.trim_end())
        .filter(|line| !line.trim().is_empty())
        .collect();
    let joined = lines.join("\n");
    if joined.chars().count() > TEXT_PREVIEW_MAX {
        joined.chars().take(TEXT_PREVIEW_MAX).collect()
    } else {
        joined
    }
}

fn shared_strings(xml: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<si") {
        let after = &rest[start..];
        let Some(gt) = after.find('>') else {
            break;
        };
        let content_start = start + gt + 1;
        let Some(end) = rest[content_start..].find("</si>") else {
            break;
        };
        let inner = &rest[content_start..content_start + end];
        items.push(xml_text(inner, &[]).trim().to_owned());
        rest = &rest[content_start + end + 5..];
    }
    items
}

fn xml_attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=\"");
    let at = tag.find(&needle)?;
    let rest = &tag[at + needle.len()..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn extract_spreadsheet(path: &Path) -> (Vec<Vec<String>>, bool) {
    let shared = zip_entry(path, "xl/sharedStrings.xml")
        .map(|bytes| shared_strings(&String::from_utf8_lossy(&bytes)))
        .unwrap_or_default();
    let entries = zip_entries(path);
    let Some(sheet) = entries
        .iter()
        .find(|name| name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml"))
    else {
        return (Vec::new(), false);
    };
    let Some(bytes) = zip_entry(path, sheet) else {
        return (Vec::new(), false);
    };
    let xml = String::from_utf8_lossy(&bytes).into_owned();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut rest = xml.as_str();
    let mut cut = false;
    while let Some(row_start) = rest.find("<row") {
        let after = &rest[row_start..];
        let Some(gt) = after.find('>') else {
            break;
        };
        let content_start = row_start + gt + 1;
        let Some(row_end) = rest[content_start..].find("</row>") else {
            break;
        };
        let row_xml = &rest[content_start..content_start + row_end];
        rest = &rest[content_start + row_end + 6..];
        let mut row = Vec::new();
        let mut cell_rest = row_xml;
        while let Some(cell_start) = cell_rest.find("<c") {
            let after_cell = &cell_rest[cell_start..];
            let Some(cell_gt) = after_cell.find('>') else {
                break;
            };
            let attrs = &after_cell[..cell_gt];
            let content = cell_start + cell_gt + 1;
            if attrs.ends_with('/') {
                cell_rest = &cell_rest[content..];
                row.push(String::new());
                continue;
            }
            let Some(cell_end) = cell_rest[content..].find("</c>") else {
                break;
            };
            let inner = &cell_rest[content..content + cell_end];
            cell_rest = &cell_rest[content + cell_end + 4..];
            let cell_type = xml_attribute(attrs, "t");
            let value = match cell_type {
                Some("s") => xml_text(inner, &[])
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| shared.get(index).cloned())
                    .unwrap_or_default(),
                Some("inlineStr") => xml_text(inner, &[]).trim().to_owned(),
                _ => xml_text(inner, &[]).trim().to_owned(),
            };
            row.push(value);
            if row.len() > 50 {
                row.truncate(50);
            }
        }
        if !row.is_empty() {
            rows.push(row);
        }
        if rows.len() >= 300 {
            cut = true;
            break;
        }
    }
    (rows, cut)
}

fn extract_document(path: &Path) -> Option<String> {
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "docx" => zip_entry(path, "word/document.xml")
            .map(|bytes| xml_text(&String::from_utf8_lossy(&bytes), &["w:p"])),
        "pptx" => {
            let mut slides: Vec<String> = zip_entries(path)
                .into_iter()
                .filter(|name| name.starts_with("ppt/slides/slide") && name.ends_with(".xml"))
                .collect();
            slides.sort_by_key(|name| {
                name.trim_start_matches("ppt/slides/slide")
                    .trim_end_matches(".xml")
                    .parse::<u64>()
                    .unwrap_or(0)
            });
            if slides.is_empty() {
                return None;
            }
            let mut out = String::new();
            for (index, slide) in slides.into_iter().take(20).enumerate() {
                if let Some(bytes) = zip_entry(path, &slide) {
                    let text = xml_text(&String::from_utf8_lossy(&bytes), &["a:p"]);
                    if !text.trim().is_empty() {
                        out.push_str(&format!("--- Slide {} ---\n{}\n\n", index + 1, text.trim()));
                    }
                }
            }
            Some(out)
        }
        "odt" | "odp" | "ods" => zip_entry(path, "content.xml").map(|bytes| {
            let xml = String::from_utf8_lossy(&bytes).into_owned();
            xml_text(
                &xml,
                &["text:p", "text:h", "table:table-cell", "table:table-row"],
            )
        }),
        _ => None,
    }
}

fn file_kind(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" => "image",
        "svg" => "svg",
        "pdf" => "pdf",
        "html" | "htm" => "html",
        "md" | "markdown" => "markdown",
        "csv" | "tsv" => "table",
        "xlsx" | "ods" => "spreadsheet",
        "docx" | "pptx" | "odt" | "odp" => "document",
        "zip" | "gz" | "tar" => "archive",
        "rs" | "py" | "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "go" | "java" | "c" | "h"
        | "cpp" | "hpp" | "cs" | "rb" | "php" | "swift" | "kt" | "sh" | "bash" | "zsh" | "sql"
        | "json" | "jsonl" | "toml" | "yaml" | "yml" | "xml" | "css" | "scss" | "less" | "txt"
        | "log" | "ini" | "cfg" | "vue" | "svelte" => "text",
        _ => "binary",
    }
}

fn ui_linked_file_info(path: &Path, label: &str) -> Value {
    let meta = std::fs::metadata(path).ok();
    let size = meta.as_ref().map(|meta| meta.len()).unwrap_or(0);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| format!(".{}", ext.to_ascii_lowercase()))
        .unwrap_or_default();
    let executable = meta.as_ref().is_some_and(|meta| {
        cfg!(unix) && std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0
    });
    let preview = matches!(
        ext.as_str(),
        ".pdf" | ".png" | ".jpg" | ".jpeg" | ".gif" | ".webp" | ".tif" | ".tiff" | ".bmp" | ".heic"
    );
    let can_open = matches!(
        ext.as_str(),
        ".pdf"
            | ".png"
            | ".jpg"
            | ".jpeg"
            | ".gif"
            | ".webp"
            | ".tif"
            | ".tiff"
            | ".bmp"
            | ".heic"
            | ".txt"
            | ".md"
            | ".csv"
            | ".tsv"
            | ".json"
            | ".log"
            | ".rtf"
            | ".docx"
            | ".xlsx"
            | ".pptx"
            | ".odt"
            | ".ods"
            | ".odp"
            | ".svg"
    ) && !executable;
    let can_browse = matches!(ext.as_str(), ".html" | ".htm");
    let can_edit = matches!(
        ext.as_str(),
        ".txt"
            | ".md"
            | ".markdown"
            | ".json"
            | ".jsonl"
            | ".log"
            | ".csv"
            | ".tsv"
            | ".yaml"
            | ".yml"
            | ".toml"
            | ".ini"
            | ".cfg"
            | ".xml"
            | ".svg"
            | ".css"
            | ".scss"
            | ".less"
            | ".js"
            | ".mjs"
            | ".cjs"
            | ".jsx"
            | ".ts"
            | ".tsx"
            | ".py"
            | ".pyi"
            | ".rb"
            | ".go"
            | ".rs"
            | ".java"
            | ".c"
            | ".h"
            | ".cpp"
            | ".hpp"
            | ".cs"
            | ".swift"
            | ".kt"
            | ".sh"
            | ".bash"
            | ".zsh"
            | ".sql"
            | ".r"
            | ".vue"
            | ".svelte"
            | ".html"
            | ".htm"
    ) || matches!(name.as_str(), "Makefile" | "Dockerfile");
    let absolute = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    json!({
        "path": absolute.to_string_lossy(),
        "relative": label,
        "name": name,
        "size": size,
        "can_open": can_open,
        "can_browse": can_browse,
        "can_edit": can_edit,
        "can_preview": cfg!(target_os = "macos") && preview,
        "reveal_label": if cfg!(target_os = "macos") { "Show in Finder" } else { "Show in folder" },
    })
}

pub(super) fn file_info_json(path: &Path, label: &str) -> Value {
    let meta = std::fs::metadata(path).ok();
    let size = meta.as_ref().map(|meta| meta.len()).unwrap_or(0);
    let kind = file_kind(path);
    let mut value = ui_linked_file_info(path, label);
    let absolute = value["path"].clone();
    if let Some(map) = value.as_object_mut() {
        map.insert("absolute".to_owned(), absolute);
        map.insert("kind".to_owned(), json!(kind));
        map.insert("size".to_owned(), json!(size));
        map.insert(
            "editable".to_owned(),
            json!(matches!(kind, "text" | "markdown" | "table")),
        );
        map.insert(
            "previewable".to_owned(),
            json!(
                matches!(
                    kind,
                    "image"
                        | "svg"
                        | "pdf"
                        | "html"
                        | "markdown"
                        | "table"
                        | "spreadsheet"
                        | "document"
                        | "text"
                ) && size <= DOWNLOAD_MAX
            ),
        );
    }
    value
}

pub(super) fn ui_file_preview_json(path: &Path, label: &str) -> Result<Value, String> {
    let info = ui_linked_file_info(path, label);
    let mut value = file_preview_json(path, label)?;
    if value.get("binary").and_then(Value::as_bool) == Some(true) {
        return Err(
            "This is a binary file or not UTF-8 text. Download it or open it with an app instead."
                .to_owned(),
        );
    }
    if let Some(message) = value.get("off").and_then(Value::as_str) {
        return Err(message.to_owned());
    }
    let original_kind = value["kind"].as_str().unwrap_or("text").to_owned();
    if let (Some(target), Some(extra)) = (value.as_object_mut(), info.as_object()) {
        for (key, item) in extra {
            target.insert(key.clone(), item.clone());
        }
    }
    let can_browse = value["can_browse"].as_bool().unwrap_or(false);
    let kind = match original_kind.as_str() {
        "markdown" | "svg" => {
            if can_browse {
                "html"
            } else {
                "text"
            }
        }
        "text" => {
            if can_browse {
                "html"
            } else {
                "text"
            }
        }
        "html" => "html",
        "table" | "spreadsheet" | "csv" => "csv",
        "document" => "text",
        other => other,
    };
    value["kind"] = json!(kind);
    value["name"] = info["name"].clone();
    value["path"] = info["path"].clone();
    value["size"] = info["size"].clone();
    Ok(value)
}

pub(super) fn read_capped(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    while bytes.len() <= limit {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        let take = read.min(limit + 1 - bytes.len());
        bytes.extend_from_slice(&buffer[..take]);
    }
    Ok(bytes)
}

pub(super) async fn workbench_files_browse(
    host: &GeneralHost,
    session: &str,
    raw_path: &str,
    session_root: bool,
) -> Result<Value, String> {
    let view = host.session(session).await?;
    let base = if session_root {
        host.general_dir().join("sessions").join(&view.meta.id)
    } else {
        PathBuf::from(&view.meta.cwd)
    };
    let raw = raw_path.to_owned();
    tokio::task::spawn_blocking(move || workbench_files_browse_sync(&base, &raw))
        .await
        .map_err(|_| "Could not browse files.".to_owned())?
}

pub(super) async fn files_get(query: &str) -> Vec<u8> {
    #[allow(clippy::needless_return)]
    return {
        let cwd = query_param(query, "cwd").unwrap_or_default();
        let q = query_param(query, "q").unwrap_or_default();
        match tokio::task::spawn_blocking(move || ws_files_for(&cwd, &q)).await {
            Ok(value) => ok(value),
            Err(_) => server_error("Could not list files."),
        }
    };
}

pub(super) async fn session_files(host: &GeneralHost, id: &str, query: &str) -> Vec<u8> {
    #[allow(clippy::needless_return)]
    return match host.session(id).await {
        Ok(view) => {
            let cwd = view.meta.cwd.clone();
            let q = query_param(query, "q").unwrap_or_default();
            match tokio::task::spawn_blocking(move || ws_files_for(&cwd, &q)).await {
                Ok(value) => ok(value),
                Err(_) => server_error("Could not list files."),
            }
        }
        Err(error) => not_found(error),
    };
}

pub(super) async fn session_image(host: &GeneralHost, id: &str, query: &str) -> Vec<u8> {
    #[allow(clippy::needless_return)]
    return match host.session(id).await {
        Ok(view) => {
            let cwd = PathBuf::from(&view.meta.cwd);
            let relative = query_param(query, "path").unwrap_or_default();
            tokio::task::spawn_blocking(move || match resolve_linked(&cwd, &relative) {
                Ok(path) => image_response(&path),
                Err(error) => bad(error),
            })
            .await
            .unwrap_or_else(|_| server_error("Could not read image."))
        }
        Err(error) => not_found(error),
    };
}

pub(super) async fn session_file(host: &GeneralHost, id: &str, query: &str) -> Vec<u8> {
    #[allow(clippy::needless_return)]
    return match query_param(query, "path") {
        Some(relative) => match host.session(id).await {
            Ok(view) => {
                let cwd = PathBuf::from(&view.meta.cwd);
                match tokio::task::spawn_blocking(move || read_workspace_file(&cwd, &relative))
                    .await
                {
                    Ok(Ok(file)) => ok(file),
                    Ok(Err(error)) => bad(error),
                    Err(_) => server_error("Could not read file."),
                }
            }
            Err(error) => not_found(error),
        },
        None => bad("path is required"),
    };
}

pub(super) async fn session_file_info(host: &GeneralHost, id: &str, query: &str) -> Vec<u8> {
    #[allow(clippy::needless_return)]
    return match query_param(query, "path") {
        Some(relative) => match host.session(id).await {
            Ok(view) => {
                let cwd = PathBuf::from(&view.meta.cwd);
                match tokio::task::spawn_blocking(move || {
                    resolve_linked(&cwd, &relative).map(|path| file_info_json(&path, &relative))
                })
                .await
                {
                    Ok(Ok(value)) => ok(value),
                    Ok(Err(error)) => bad(error),
                    Err(_) => server_error("Could not inspect file."),
                }
            }
            Err(error) => not_found(error),
        },
        None => bad("path is required"),
    };
}

pub(super) async fn session_file_preview(host: &GeneralHost, id: &str, query: &str) -> Vec<u8> {
    #[allow(clippy::needless_return)]
    return match query_param(query, "path") {
        Some(relative) => match host.session(id).await {
            Ok(view) => {
                let cwd = PathBuf::from(&view.meta.cwd);
                match tokio::task::spawn_blocking(move || {
                    let path = resolve_linked(&cwd, &relative)?;
                    ui_file_preview_json(&path, &relative)
                })
                .await
                {
                    Ok(Ok(preview)) => ok(preview),
                    Ok(Err(error)) => bad(error),
                    Err(_) => server_error("Could not preview file."),
                }
            }
            Err(error) => not_found(error),
        },
        None => bad("path is required"),
    };
}

pub(super) async fn session_pdf(host: &GeneralHost, id: &str, query: &str) -> Vec<u8> {
    #[allow(clippy::needless_return)]
    return match query_param(query, "path") {
        Some(relative) => match host.session(id).await {
            Ok(view) => {
                let cwd = PathBuf::from(&view.meta.cwd);
                tokio::task::spawn_blocking(move || match resolve_linked(&cwd, &relative) {
                    Ok(path) => match read_capped(&path, 30_000_000) {
                        Ok(bytes) if bytes.len() <= 30_000_000 && bytes.starts_with(b"%PDF") => {
                            response(
                                "200 OK",
                                "application/pdf",
                                &[
                                    ("Content-Disposition", "inline"),
                                    ("Content-Security-Policy", "sandbox; frame-ancestors 'self'"),
                                    ("Cache-Control", "no-store"),
                                ],
                                &bytes,
                            )
                        }
                        Ok(_) => fail("415 Unsupported Media Type", "Not a PDF."),
                        Err(error) => bad(error),
                    },
                    Err(error) => bad(error),
                })
                .await
                .unwrap_or_else(|_| server_error("Could not read PDF."))
            }
            Err(error) => not_found(error),
        },
        None => bad("path is required"),
    };
}

pub(super) async fn session_download(host: &GeneralHost, id: &str, query: &str) -> Vec<u8> {
    #[allow(clippy::needless_return)]
    return match query_param(query, "path") {
        Some(relative) => match host.session(id).await {
            Ok(view) => {
                let cwd = PathBuf::from(&view.meta.cwd);
                tokio::task::spawn_blocking(move || match resolve_linked(&cwd, &relative) {
                    Ok(path) => {
                        let meta = std::fs::metadata(&path).map_err(|error| error.to_string());
                        match meta {
                            Ok(meta) if meta.len() > DOWNLOAD_MAX => fail(
                                "413 Payload Too Large",
                                "This file is too large to download here.",
                            ),
                            Ok(_) => match std::fs::read(&path) {
                                Ok(bytes) => {
                                    let name = path
                                        .file_name()
                                        .map(|name| name.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| "download".to_owned());
                                    let safe: String = name
                                        .chars()
                                        .filter(|ch| *ch != '"' && *ch != '\n' && *ch != '\r')
                                        .collect();
                                    response(
                                        "200 OK",
                                        "application/octet-stream",
                                        &[
                                            (
                                                "Content-Disposition",
                                                &format!("attachment; filename=\"{safe}\""),
                                            ),
                                            (
                                                "Content-Security-Policy",
                                                "sandbox; default-src 'none'",
                                            ),
                                            ("Cache-Control", "no-store"),
                                        ],
                                        &bytes,
                                    )
                                }
                                Err(error) => bad(error.to_string()),
                            },
                            Err(error) => bad(error),
                        }
                    }
                    Err(error) => bad(error),
                })
                .await
                .unwrap_or_else(|_| server_error("Could not read download."))
            }
            Err(error) => not_found(error),
        },
        None => bad("path is required"),
    };
}

pub(super) async fn session_skills(host: &GeneralHost, id: &str) -> Vec<u8> {
    #[allow(clippy::needless_return)]
    return match host.session(id).await {
        Ok(view) => {
            let cwd = PathBuf::from(&view.meta.cwd);
            match tokio::task::spawn_blocking(move || project_skills(&cwd)).await {
                Ok(items) => ok(json!({"items": items})),
                Err(_) => server_error("Could not list project skills."),
            }
        }
        Err(error) => not_found(error),
    };
}

pub(super) async fn session_csv(host: &GeneralHost, id: &str, query: &str) -> Vec<u8> {
    #[allow(clippy::needless_return)]
    return match query_param(query, "path") {
        Some(relative) => match host.session(id).await {
            Ok(view) => {
                let cwd = PathBuf::from(&view.meta.cwd);
                tokio::task::spawn_blocking(move || match resolve_linked(&cwd, &relative) {
                    Ok(path) => csv_preview_json(&path, &relative),
                    Err(error) => bad(error),
                })
                .await
                .unwrap_or_else(|_| server_error("Could not preview CSV."))
            }
            Err(error) => not_found(error),
        },
        None => bad("path is required"),
    };
}

pub(super) async fn workbench_csv(host: &GeneralHost, query: &str) -> Vec<u8> {
    #[allow(clippy::needless_return)]
    return {
        let session = query_param(query, "session").unwrap_or_default();
        let relative = query_param(query, "path").unwrap_or_default();
        match host.session(&session).await {
            Ok(view) => {
                let cwd = PathBuf::from(&view.meta.cwd);
                tokio::task::spawn_blocking(move || match resolve_linked(&cwd, &relative) {
                    Ok(path) => csv_preview_json(&path, &relative),
                    Err(error) => bad(error),
                })
                .await
                .unwrap_or_else(|_| server_error("Could not preview CSV."))
            }
            Err(error) => not_found(error),
        }
    };
}

pub(super) async fn workbench_files(host: &GeneralHost, query: &str) -> Vec<u8> {
    #[allow(clippy::needless_return)]
    return {
        if let Some(session) = query_param(query, "session").filter(|value| !value.is_empty()) {
            let path = query_param(query, "path").unwrap_or_default();
            let session_root = query_param(query, "root").as_deref() == Some("session");
            match workbench_files_browse(host, &session, &path, session_root).await {
                Ok(value) => ok(value),
                Err(error) => bad(error),
            }
        } else {
            let folder = query_param(query, "folder")
                .or_else(|| query_param(query, "cwd"))
                .unwrap_or_default();
            let path = query_param(query, "path").unwrap_or_default();
            match tokio::task::spawn_blocking(move || ui_folder_browse(&folder, &path)).await {
                Ok(Ok(value)) => ok(value),
                Ok(Err(error)) => bad(error),
                Err(_) => server_error("Could not browse folders."),
            }
        }
    };
}

fn workbench_files_browse_sync(base: &Path, raw_path: &str) -> Result<Value, String> {
    if !base.is_dir() {
        return Err("The working folder is missing.".to_owned());
    }
    let base_canonical = base.canonicalize().map_err(|error| error.to_string())?;
    let raw_trimmed = raw_path.trim();
    let folder = if Path::new(raw_trimmed).is_absolute() {
        raw_trimmed
            .parse::<PathBuf>()
            .ok()
            .and_then(|path| path.canonicalize().ok())
            .ok_or_else(|| "That folder is not available.".to_owned())?
    } else {
        let relative = raw_trimmed.trim_start_matches("./").trim_matches('/');
        if relative.split(['/', '\\']).any(|part| part == "..") {
            return Err("That path is outside the workspace.".to_owned());
        }
        if relative.is_empty() || relative == "." {
            base_canonical.clone()
        } else {
            base_canonical
                .join(relative)
                .canonicalize()
                .map_err(|_| "That folder is not available.".to_owned())?
        }
    };
    if !folder.is_dir() {
        return Err("Select a directory.".to_owned());
    }
    if !folder.starts_with(&base_canonical) {
        return Err("That path is outside the workspace.".to_owned());
    }
    let current = folder
        .strip_prefix(&base_canonical)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut entries: Vec<_> = std::fs::read_dir(&folder)
        .map_err(|error| error.to_string())?
        .flatten()
        .collect();
    entries.sort_by_key(|entry| {
        let path = entry.path();
        let is_file = !path.is_dir();
        (is_file, entry.file_name().to_string_lossy().to_lowercase())
    });
    let mut rows = Vec::new();
    let mut cut = false;
    for entry in entries {
        if rows.len() >= 2000 {
            cut = true;
            break;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let symlink = meta.file_type().is_symlink();
        let Ok(canonical) = path.canonicalize() else {
            continue;
        };
        if !canonical.starts_with(&base_canonical) {
            continue;
        }
        let directory = canonical.is_dir();
        let info = std::fs::metadata(&canonical).ok();
        rows.push(json!({
            "name": name,
            "path": canonical.to_string_lossy(),
            "absolute": canonical.to_string_lossy(),
            "directory": directory,
            "bytes": info.as_ref().map(|value| value.len()).unwrap_or(0),
            "modified": info
                .as_ref()
                .and_then(|value| value.modified().ok())
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs_f64())
                .unwrap_or(0.0),
            "symlink": symlink,
        }));
    }
    Ok(json!({
        "root": base_canonical.to_string_lossy(),
        "folder": folder.to_string_lossy(),
        "relative": current,
        "items": rows,
        "cut": cut,
    }))
}

pub(super) fn ws_files_for(cwd: &str, query: &str) -> Value {
    let root = Path::new(cwd);
    let mut files = if root.is_dir() {
        list_workspace(root)
    } else {
        Vec::new()
    };
    if !query.trim().is_empty() {
        let needle = query.to_lowercase();
        files.retain(|path| path.to_lowercase().contains(&needle));
    }
    json!({"files": files})
}

fn parse_csv_text(text: &str, delimiter: char) -> (Vec<Vec<String>>, bool) {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut cut = false;
    let mut pending = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if rows.len() == 1000 {
            return (rows, true);
        }
        pending = true;
        if quoted {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            } else {
                field.push(ch);
            }
        } else if ch == '"' && field.is_empty() {
            quoted = true;
        } else if ch == delimiter || ch == '\n' || ch == '\r' {
            if row.len() == 100 {
                cut = true;
                field.clear();
            } else {
                row.push(std::mem::take(&mut field));
            }
            if ch != delimiter {
                if ch == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                rows.push(std::mem::take(&mut row));
                pending = false;
            }
        } else {
            field.push(ch);
        }
    }
    if pending {
        if row.len() < 100 {
            row.push(field);
        } else {
            cut = true;
        }
        rows.push(row);
    }
    (rows, cut)
}

fn table_preview(path: &Path, label: &str) -> Result<Value, String> {
    let bytes = read_capped(path, 2_000_000)?;
    if bytes.len() > 2_000_000 {
        return Err("CSV preview is limited to 2 MB.".into());
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| "CSV must be UTF-8 encoded.")?;
    let tsv = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("tsv"));
    let (rows, cut) = parse_csv_text(
        text.trim_start_matches('\u{feff}'),
        if tsv { '\t' } else { ',' },
    );
    Ok(json!({"rows": rows, "cut": cut, "path": label}))
}

pub(super) fn csv_preview_json(path: &Path, label: &str) -> Vec<u8> {
    if path.metadata().is_ok_and(|m| m.len() > 2_000_000) {
        return fail("413 Payload Too Large", "CSV preview is limited to 2 MB.");
    }
    match table_preview(path, label) {
        Ok(table) => ok(table),
        Err(error) => bad(error),
    }
}

pub(super) fn image_response(path: &Path) -> Vec<u8> {
    let Some(mime) = preview_content_type(path).filter(|m| m.starts_with("image/")) else {
        return fail("415 Unsupported Media Type", "Not an image.");
    };
    match read_capped(path, IMAGE_PREVIEW_MAX as usize) {
        Ok(bytes) if bytes.len() as u64 <= IMAGE_PREVIEW_MAX => response(
            "200 OK",
            mime,
            &[
                ("Content-Security-Policy", "sandbox; default-src 'none'"),
                ("X-Content-Type-Options", "nosniff"),
                ("Cache-Control", "no-store"),
            ],
            &bytes,
        ),
        Ok(_) => fail("413 Payload Too Large", "Image too large."),
        Err(error) => bad(error),
    }
}

fn file_preview_json(path: &Path, label: &str) -> Result<Value, String> {
    let meta = std::fs::metadata(path).map_err(|error| error.to_string())?;
    let kind = file_kind(path);
    let size = meta.len();
    let mut value = json!({
        "path": label,
        "size": size,
        "kind": kind,
        "truncated": false,
    });
    match kind {
        "image" => {
            if size > IMAGE_PREVIEW_MAX {
                value["off"] = json!("The image is too large to preview.");
                return Ok(value);
            }
            let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
            let ext = path
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("")
                .to_lowercase();
            let mime = match ext.as_str() {
                "png" => "image/png",
                "jpg" | "jpeg" => "image/jpeg",
                "gif" => "image/gif",
                "webp" => "image/webp",
                "bmp" => "image/bmp",
                _ => "application/octet-stream",
            };
            let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
            value["mime"] = json!(mime);
            value["dataUrl"] = json!(format!("data:{mime};base64,{encoded}"));
        }
        "pdf" => {}
        "spreadsheet" => {
            let (rows, cut) = extract_spreadsheet(path);
            if rows.is_empty() {
                value["off"] = json!("This spreadsheet could not be previewed; use Download.");
            } else {
                value["kind"] = json!("table");
                value["rows"] = json!(rows);
                value["cut"] = json!(cut);
            }
        }
        "document" => {
            if let Some(text) = extract_document(path) {
                let truncated = text.chars().count() > TEXT_PREVIEW_MAX;
                let capped: String = text.chars().take(TEXT_PREVIEW_MAX).collect();
                value["truncated"] = json!(truncated);
                value["text"] = json!(capped);
            } else {
                value["off"] = json!("Preview is unavailable for this document; use Download.");
            }
        }
        "table" => {
            let mut table = table_preview(path, label)?;
            value["rows"] = table["rows"].take();
            value["cut"] = table["cut"].take();
        }
        "text" | "markdown" | "html" | "svg" => {
            if kind == "html"
                && let Some(url) = preview_url(path)
            {
                value["preview_url"] = json!(url);
            }
            let bytes = read_capped(path, TEXT_PREVIEW_MAX).map_err(|error| error.to_string())?;
            let truncated = bytes.len() > TEXT_PREVIEW_MAX;
            let slice = &bytes[..bytes.len().min(TEXT_PREVIEW_MAX)];
            let text = String::from_utf8_lossy(slice).into_owned();
            value["truncated"] = json!(truncated);
            value["text"] = json!(text);
        }
        _ => {
            let bytes = read_capped(path, 8192).map_err(|error| error.to_string())?;
            if bytes[..bytes.len().min(8192)].contains(&0) {
                value["binary"] = json!(true);
            } else {
                let bytes =
                    read_capped(path, TEXT_PREVIEW_MAX).map_err(|error| error.to_string())?;
                let truncated = bytes.len() > TEXT_PREVIEW_MAX;
                value["truncated"] = json!(truncated);
                value["kind"] = json!("text");
                value["text"] = json!(String::from_utf8_lossy(
                    &bytes[..bytes.len().min(TEXT_PREVIEW_MAX)]
                ));
            }
        }
    }
    Ok(value)
}

pub(super) fn launch_file_action(
    path: &Path,
    action: &str,
    editor: &str,
    line: u64,
) -> Result<(), String> {
    if !matches!(action, "reveal" | "open" | "preview" | "editor") {
        return Err(format!("unknown file action {action}"));
    }
    let mut command = if cfg!(target_os = "macos") {
        let mut command = Command::new("/usr/bin/open");
        match action {
            "reveal" => {
                command.arg("-R").arg(path);
            }
            "preview" => {
                command.arg("-a").arg("Preview").arg(path);
            }
            "editor" => {
                let app = match editor {
                    "code" => "Visual Studio Code",
                    "cursor" => "Cursor",
                    "windsurf" => "Windsurf",
                    "zed" => "Zed",
                    _ => return Err("Choose a supported editor.".to_owned()),
                };
                command.arg("-a").arg(app).arg(path);
            }
            _ => {
                command.arg(path);
            }
        }
        command
    } else if cfg!(target_os = "windows") {
        let mut command = Command::new("explorer");
        if action == "reveal" {
            command.arg(format!("/select,{}", path.display()));
        } else {
            command.arg(path);
        }
        command
    } else if action == "editor" {
        let program = match editor {
            "code" | "cursor" | "windsurf" | "zed" => editor,
            _ => return Err("Choose a supported editor.".to_owned()),
        };
        let mut command = Command::new(program);
        if line > 1 && editor != "zed" {
            command
                .arg("--goto")
                .arg(format!("{}:{line}", path.display()));
        } else {
            command.arg(path);
        }
        command
    } else {
        let mut command = Command::new("xdg-open");
        if action == "reveal" {
            if let Some(parent) = path.parent() {
                command.arg(parent);
            } else {
                command.arg(path);
            }
        } else {
            command.arg(path);
        }
        command
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

pub(super) fn read_workspace_file(root: &Path, relative: &str) -> Result<Value, String> {
    if relative.trim().is_empty()
        || Path::new(relative).is_absolute()
        || relative.split('/').any(|part| part == "..")
    {
        return Err("path must stay inside the workspaces".to_owned());
    }
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let path = root.join(relative);
    let resolved = path.canonicalize().map_err(|error| error.to_string())?;
    if !resolved.starts_with(&root) {
        return Err("path is outside the workspace".to_owned());
    }
    let meta = std::fs::metadata(&resolved).map_err(|error| error.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".to_owned());
    }
    const MAX_TEXT: usize = 256 * 1024;
    const MAX_IMAGE: u64 = 6 * 1024 * 1024;
    let lower = relative.to_lowercase();
    let image = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg"]
        .iter()
        .find(|ext| lower.ends_with(**ext))
        .copied();
    if let Some(ext) = image {
        if meta.len() > MAX_IMAGE {
            return Err("image is too large to preview".to_owned());
        }
        let bytes = std::fs::read(&resolved).map_err(|error| error.to_string())?;
        let mime = match ext {
            ".png" => "image/png",
            ".jpg" | ".jpeg" => "image/jpeg",
            ".gif" => "image/gif",
            ".webp" => "image/webp",
            ".svg" => "image/svg+xml",
            _ => "application/octet-stream",
        };
        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
        return Ok(json!({
            "path": relative,
            "size": meta.len(),
            "mime": mime,
            "dataUrl": format!("data:{mime};base64,{encoded}")
        }));
    }
    let bytes = read_capped(&resolved, MAX_TEXT)?;
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return Ok(json!({
            "path": relative,
            "size": meta.len(),
            "mime": "application/octet-stream",
            "binary": true
        }));
    }
    let truncated = bytes.len() > MAX_TEXT;
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_TEXT)]).into_owned();
    Ok(json!({
        "path": relative,
        "size": meta.len(),
        "mime": "text/plain",
        "truncated": truncated,
        "text": text
    }))
}

#[cfg(test)]
mod tests {
    use super::{parse_csv_text, read_workspace_file};

    #[test]
    fn table_preview_handles_quotes_line_endings_and_limits() {
        let (rows, cut) = parse_csv_text("a,b,\r\n\"x,\ny\",\"\"\"z\"\"\",尾\r", ',');
        assert_eq!(rows, [["a", "b", ""], ["x,\ny", "\"z\"", "尾"]]);
        assert!(!cut);
        assert_eq!(parse_csv_text("a\tb\t", '\t').0, [["a", "b", ""]]);
        let full = "a\n".repeat(1000);
        assert!(!parse_csv_text(&full, ',').1);
        let (rows, cut) = parse_csv_text(&(full + "b"), ',');
        assert!(cut);
        assert_eq!(rows.len(), 1000);
        assert!(!parse_csv_text(&",".repeat(99), ',').1);
        let (rows, cut) = parse_csv_text(&",".repeat(100), ',');
        assert!(cut);
        assert_eq!(rows[0].len(), 100);
    }

    #[test]
    fn workspace_file_read_is_capped_before_decoding() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let large = "a".repeat(512 * 1024);
        std::fs::write(root.join("large.txt"), &large).unwrap();
        let value = read_workspace_file(root, "large.txt").unwrap();
        assert_eq!(value["size"], large.len());
        assert_eq!(value["truncated"], true);
        assert_eq!(value["text"].as_str().unwrap().len(), 256 * 1024);
        std::fs::write(root.join("binary.bin"), [b'a'; 8192]).unwrap();
        let binary = read_workspace_file(root, "binary.bin").unwrap();
        assert!(binary.get("binary").is_none());
        let mut content = vec![b'x'; 4096];
        content.push(0);
        std::fs::write(root.join("null.bin"), content).unwrap();
        let binary = read_workspace_file(root, "null.bin").unwrap();
        assert_eq!(binary["binary"], true);
        assert!(binary.get("text").is_none());
    }
}
