//! Self-developed full-screen terminal UI for General, built on ratatui + crossterm.
use agent_local::{
    GeneralEvent, GeneralHost, GeneralTurn, ProviderKind, SessionMeta, TranscriptEntry,
};
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
        MouseEventKind,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use std::io::{self, Stdout, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Clone, Copy)]
struct Palette {
    bg: Color,
    panel: Color,
    line: Color,
    text: Color,
    dim: Color,
    accent: Color,
    green: Color,
    red: Color,
    yellow: Color,
}

const DARK: Palette = Palette {
    bg: Color::Rgb(18, 22, 21),
    panel: Color::Rgb(30, 36, 35),
    line: Color::Rgb(41, 48, 47),
    text: Color::Rgb(227, 232, 229),
    dim: Color::Rgb(159, 169, 166),
    accent: Color::Rgb(108, 181, 174),
    green: Color::Rgb(108, 181, 174),
    red: Color::Rgb(226, 125, 114),
    yellow: Color::Rgb(219, 166, 70),
};

const LIGHT: Palette = Palette {
    bg: Color::Rgb(241, 242, 240),
    panel: Color::Rgb(249, 250, 248),
    line: Color::Rgb(220, 223, 219),
    text: Color::Rgb(28, 34, 32),
    dim: Color::Rgb(79, 88, 86),
    accent: Color::Rgb(29, 101, 99),
    green: Color::Rgb(29, 101, 99),
    red: Color::Rgb(168, 64, 58),
    yellow: Color::Rgb(140, 91, 12),
};

enum UiMsg {
    Host(GeneralEvent),
    Finished(Box<Result<GeneralTurn, String>>),
}

#[derive(Clone)]
enum UiEntry {
    User(String),
    Assistant(String),
    Reasoning(String),
    Tool {
        id: String,
        command: String,
        status: String,
        output: String,
    },
    Error(String),
    Info(String),
}

struct LoginPrompt {
    provider: ProviderKind,
    env: String,
    model: String,
    api_base: Option<String>,
}

struct PasteBlock {
    label: String,
    text: String,
}

struct HistorySearch {
    query: String,
    matches: Vec<usize>,
    selected: usize,
}

fn is_image_path(value: &str) -> bool {
    let lower = value.to_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn parse_dropped_paths(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = text.trim().chars();
    while let Some(ch) = chars.next() {
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            } else if ch == '\\' && active == '"' {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            } else {
                current.push(ch);
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '\\' => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            ch if ch.is_whitespace() => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            other => current.push(other),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Read an image from the system clipboard as a data URL. Uses native helpers
/// (`osascript` on macOS, `wl-paste`/`xclip` on Linux).
fn clipboard_image() -> Option<String> {
    use base64::Engine as _;
    use std::process::Command;
    let bytes = if cfg!(target_os = "macos") {
        let path =
            std::env::temp_dir().join(format!("jeeves-clipboard-{}.png", std::process::id()));
        let path_text = path.to_string_lossy().replace('"', "\\\"");
        let script = format!(
            "set pngData to the clipboard as «class PNGf»\nset outFile to open for access POSIX file \"{path_text}\" with write permission\nset eof outFile to 0\nwrite pngData to outFile\nclose access outFile"
        );
        let status = Command::new("osascript")
            .arg("-e")
            .arg(script)
            .status()
            .ok();
        let bytes = if status.is_some_and(|status| status.success()) {
            std::fs::read(&path).unwrap_or_default()
        } else {
            Vec::new()
        };
        let _ = std::fs::remove_file(&path);
        bytes
    } else {
        for (program, args) in [
            ("wl-paste", vec!["--no-newline", "--type", "image/png"]),
            (
                "xclip",
                vec!["-selection", "clipboard", "-t", "image/png", "-o"],
            ),
        ] {
            if let Ok(output) = Command::new(program).args(&args).output()
                && output.status.success()
                && !output.stdout.is_empty()
                && let Some(mime) = detect_image_mime(&output.stdout)
            {
                return Some(format!(
                    "data:{mime};base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(&output.stdout)
                ));
            }
        }
        Vec::new()
    };
    if bytes.is_empty() {
        return None;
    }
    let mime = detect_image_mime(&bytes)?;
    Some(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    ))
}

fn auto_theme() -> Palette {
    if let Ok(value) = std::env::var("JEEVES_THEME") {
        match value.trim() {
            "light" => return LIGHT,
            "dark" => return DARK,
            _ => {}
        }
    }
    if let Ok(value) = std::env::var("COLORFGBG")
        && let Some(bg) = value
            .rsplit(';')
            .next()
            .and_then(|part| part.parse::<u8>().ok())
        && bg >= 7
    {
        return LIGHT;
    }
    DARK
}

struct App {
    host: GeneralHost,
    session_id: String,
    meta: SessionMeta,
    cwd: PathBuf,
    entries: Vec<UiEntry>,
    streaming_text: String,
    streaming_reason: String,
    input: Vec<char>,
    cursor: usize,
    history: Vec<String>,
    history_pos: Option<usize>,
    history_path: PathBuf,
    file_cache: Vec<String>,
    suggestions: Vec<String>,
    suggestion_index: usize,
    attachments: Vec<String>,
    scroll_back: usize,
    busy: bool,
    status: String,
    abort: Option<tokio::task::AbortHandle>,
    tx: mpsc::UnboundedSender<UiMsg>,
    quit: bool,
    spinner: usize,
    palette: Palette,
    login: Option<LoginPrompt>,
    vim: bool,
    vim_normal: bool,
    vim_pending: Option<char>,
    register: String,
    pastes: Vec<PasteBlock>,
    history_search: Option<HistorySearch>,
    selection: Option<((u16, u16), (u16, u16))>,
    chat_rect: Rect,
    chat_cells: Vec<Vec<String>>,
    expanded_tools: bool,
    show_thinking: bool,
    pending_edit: Option<PathBuf>,
}

fn short_id(id: &str) -> &str {
    &id[..id.len().min(8)]
}

fn parse_entries(transcript: &[TranscriptEntry]) -> Vec<UiEntry> {
    transcript
        .iter()
        .map(|entry| match entry {
            TranscriptEntry::User { text } => UiEntry::User(text.clone()),
            TranscriptEntry::Assistant { text } => UiEntry::Assistant(text.clone()),
            TranscriptEntry::Tool {
                id,
                command,
                status,
                output,
            } => UiEntry::Tool {
                id: id.clone(),
                command: command.clone(),
                status: status.clone(),
                output: output.clone(),
            },
            TranscriptEntry::Error { message } => UiEntry::Error(message.clone()),
            TranscriptEntry::Compaction { note } => UiEntry::Info(note.clone()),
            TranscriptEntry::Shell {
                command,
                output,
                rc,
                shared,
            } => UiEntry::Tool {
                id: "shell".to_owned(),
                command: format!("!{command}"),
                status: format!(
                    "shell rc {} · {}",
                    rc.map_or_else(|| "signal".to_owned(), |code| code.to_string()),
                    if *shared { "shared" } else { "local" }
                ),
                output: output.clone(),
            },
        })
        .collect()
}

fn collect_files(cwd: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>, depth: usize) {
        if out.len() >= 1500 || depth > 5 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut list: Vec<_> = entries.flatten().collect();
        list.sort_by_key(|entry| entry.file_name());
        for entry in list {
            if out.len() >= 1500 {
                break;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if matches!(
                name.as_str(),
                ".git" | "node_modules" | "target" | ".jeeves"
            ) || name.starts_with('.')
            {
                continue;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let relative = path.strip_prefix(root).unwrap_or(&path);
            if kind.is_dir() {
                out.push(format!("{}/", relative.to_string_lossy()));
                walk(root, &path, out, depth + 1);
            } else if kind.is_file() {
                out.push(relative.to_string_lossy().into_owned());
            }
        }
    }
    let mut out = Vec::new();
    walk(cwd, cwd, &mut out, 0);
    out
}

fn copy_to_clipboard(text: &str) -> bool {
    let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else {
        &[("wl-copy", &[]), ("xclip", &["-selection", "clipboard"])]
    };
    for (program, args) in candidates {
        if let Ok(mut child) = std::process::Command::new(program)
            .args(*args)
            .stdin(std::process::Stdio::piped())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if child.wait().is_ok_and(|status| status.success()) {
                return true;
            }
        }
    }
    false
}

fn login_service(
    name: &str,
) -> Option<(
    ProviderKind,
    &'static str,
    &'static str,
    Option<&'static str>,
)> {
    Some(match name {
        "openai" | "gpt" | "openai-responses" => {
            (ProviderKind::Gpt, "OPENAI_API_KEY", "gpt-6.2-sol", None)
        }
        "deepseek" => (
            ProviderKind::DeepSeek,
            "DEEPSEEK_API_KEY",
            "deepseek-chat",
            None,
        ),
        "anthropic" | "claude" => (
            ProviderKind::Anthropic,
            "ANTHROPIC_API_KEY",
            "claude-sonnet-4-6",
            None,
        ),
        "openrouter" => (
            ProviderKind::Chat,
            "OPENROUTER_API_KEY",
            "openai/gpt-4o-mini",
            Some("https://openrouter.ai/api/v1"),
        ),
        "ollama" => (
            ProviderKind::Chat,
            "OLLAMA_API_KEY",
            "llama3.1",
            Some("http://127.0.0.1:11434/v1"),
        ),
        "xai" | "grok" => (
            ProviderKind::Chat,
            "XAI_API_KEY",
            "grok-4",
            Some("https://api.x.ai/v1"),
        ),
        "groq" => (
            ProviderKind::Chat,
            "GROQ_API_KEY",
            "openai/gpt-oss-120b",
            Some("https://api.groq.com/openai/v1"),
        ),
        "mistral" => (
            ProviderKind::Chat,
            "MISTRAL_API_KEY",
            "mistral-large-latest",
            Some("https://api.mistral.ai/v1"),
        ),
        "together" => (
            ProviderKind::Chat,
            "TOGETHER_API_KEY",
            "meta-llama/Llama-3.3-70B-Instruct-Turbo",
            Some("https://api.together.xyz/v1"),
        ),
        "fireworks" => (
            ProviderKind::Chat,
            "FIREWORKS_API_KEY",
            "accounts/fireworks/models/llama-v3p3-70b-instruct",
            Some("https://api.fireworks.ai/inference/v1"),
        ),
        "cerebras" => (
            ProviderKind::Chat,
            "CEREBRAS_API_KEY",
            "llama-3.3-70b",
            Some("https://api.cerebras.ai/v1"),
        ),
        "deepinfra" => (
            ProviderKind::Chat,
            "DEEPINFRA_API_KEY",
            "meta-llama/Llama-3.3-70B-Instruct",
            Some("https://api.deepinfra.com/v1/openai"),
        ),
        "perplexity" => (
            ProviderKind::Chat,
            "PERPLEXITY_API_KEY",
            "sonar-pro",
            Some("https://api.perplexity.ai"),
        ),
        "gemini" => (
            ProviderKind::Chat,
            "GEMINI_API_KEY",
            "gemini-2.5-flash",
            Some("https://generativelanguage.googleapis.com/v1beta/openai"),
        ),
        "openai-chat" | "chat" | "compatible" => (ProviderKind::Chat, "OPENAI_API_KEY", "", None),
        _ => return None,
    })
}

impl App {
    fn flush_streaming(&mut self) {
        if !self.streaming_reason.trim().is_empty() {
            self.entries.push(UiEntry::Reasoning(std::mem::take(
                &mut self.streaming_reason,
            )));
        }
        self.streaming_reason.clear();
        if !self.streaming_text.trim().is_empty() {
            self.entries
                .push(UiEntry::Assistant(std::mem::take(&mut self.streaming_text)));
        }
        self.streaming_text.clear();
    }

    fn apply_event(&mut self, event: GeneralEvent) {
        match event {
            GeneralEvent::User { text } => {
                self.entries.push(UiEntry::User(text));
                self.scroll_back = 0;
            }
            GeneralEvent::StreamReset => {
                self.streaming_text.clear();
                self.streaming_reason.clear();
            }
            GeneralEvent::TextDelta { delta } => {
                self.streaming_text.push_str(&delta);
                self.scroll_back = 0;
            }
            GeneralEvent::ReasoningDelta { delta } => {
                if self.show_thinking {
                    self.streaming_reason.push_str(&delta);
                }
            }
            GeneralEvent::ToolStart { id, command } => {
                self.flush_streaming();
                self.entries.push(UiEntry::Tool {
                    id,
                    command,
                    status: "running".to_owned(),
                    output: String::new(),
                });
                self.scroll_back = 0;
            }
            GeneralEvent::ToolOutput { id, delta, .. } => {
                if let Some(UiEntry::Tool { output, .. }) = self.entries.iter_mut().rev().find(
                    |entry| matches!(entry, UiEntry::Tool { id: current, .. } if *current == id),
                ) && output.len() < 60_000
                {
                    output.push_str(&delta);
                }
                self.scroll_back = 0;
            }
            GeneralEvent::ToolEnd {
                id,
                ok,
                status,
                output,
            } => {
                let shown = if ok {
                    status
                } else {
                    format!("failed ({status})")
                };
                if let Some(UiEntry::Tool {
                    status: current_status,
                    output: current_output,
                    ..
                }) = self.entries.iter_mut().rev().find(
                    |entry| matches!(entry, UiEntry::Tool { id: current, .. } if *current == id),
                ) {
                    *current_status = shown;
                    if !output.is_empty() {
                        *current_output = output;
                    }
                }
                self.scroll_back = 0;
            }
            GeneralEvent::Error { message } => {
                self.entries.push(UiEntry::Error(message));
                self.scroll_back = 0;
            }
            GeneralEvent::TurnDone { answer, .. } => {
                if !self.streaming_reason.trim().is_empty() {
                    self.entries.push(UiEntry::Reasoning(std::mem::take(
                        &mut self.streaming_reason,
                    )));
                }
                let streamed = std::mem::take(&mut self.streaming_text);
                if let Some(answer) = answer.filter(|value| !value.trim().is_empty()) {
                    if streamed.trim() != answer.trim() {
                        self.entries.push(UiEntry::Assistant(answer));
                    } else if !streamed.trim().is_empty() {
                        self.entries.push(UiEntry::Assistant(streamed));
                    }
                } else if !streamed.trim().is_empty() {
                    self.entries.push(UiEntry::Assistant(streamed));
                }
                self.scroll_back = 0;
            }
        }
    }

    fn push_info(&mut self, text: impl Into<String>) {
        self.entries.push(UiEntry::Info(text.into()));
        self.scroll_back = 0;
    }

    fn paste_label(&self, index: usize) -> String {
        let number = self.input[..index]
            .iter()
            .filter(|item| **item == '\u{E000}')
            .count();
        self.pastes
            .get(number)
            .map(|block| block.label.clone())
            .unwrap_or_else(|| "[Pasted text]".to_owned())
    }

    fn display_input(&self) -> String {
        let mut out = String::new();
        for (index, ch) in self.input.iter().enumerate() {
            if *ch == '\u{E000}' {
                out.push_str(&self.paste_label(index));
            } else {
                out.push(*ch);
            }
        }
        out
    }

    fn display_char_index(&self) -> usize {
        let mut count = 0;
        for (index, ch) in self.input.iter().enumerate().take(self.cursor) {
            if *ch == '\u{E000}' {
                count += self.paste_label(index).chars().count();
            } else {
                count += 1;
            }
        }
        count
    }

    fn expanded_input(&self) -> String {
        let mut out = String::new();
        let mut paste_number = 0;
        for ch in &self.input {
            if *ch == '\u{E000}' {
                if let Some(block) = self.pastes.get(paste_number) {
                    out.push_str(&block.text);
                }
                paste_number += 1;
            } else {
                out.push(*ch);
            }
        }
        out
    }

    fn add_paste(&mut self, text: String) {
        let lines = text.lines().count().max(1);
        let label = format!(
            "[Pasted text #{} +{} lines]",
            self.pastes.len() + 1,
            lines.saturating_sub(1)
        );
        self.pastes.push(PasteBlock { label, text });
        self.input.insert(self.cursor, '\u{E000}');
        self.cursor += 1;
    }

    fn handle_paste(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        if normalized.trim().is_empty() {
            return;
        }
        if normalized.lines().count() > 3 || normalized.chars().count() > 500 {
            self.add_paste(normalized);
        } else {
            self.insert_text(&normalized);
        }
    }

    fn insert_text(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        for ch in text.chars() {
            self.input.insert(self.cursor, ch);
            self.cursor += 1;
        }
        self.refresh_suggestions();
    }

    fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.input.remove(self.cursor);
            self.refresh_suggestions();
        }
    }

    fn delete(&mut self) {
        if self.cursor < self.input.len() {
            self.input.remove(self.cursor);
            self.refresh_suggestions();
        }
    }

    fn at_token(&self) -> Option<(usize, String)> {
        let mut start = self.cursor;
        while start > 0 && !self.input[start - 1].is_whitespace() {
            start -= 1;
        }
        if start < self.cursor && self.input[start] == '@' {
            let query: String = self.input[start + 1..self.cursor].iter().collect();
            Some((start, query))
        } else {
            None
        }
    }

    fn refresh_suggestions(&mut self) {
        let Some((_, query)) = self.at_token() else {
            self.suggestions.clear();
            self.suggestion_index = 0;
            return;
        };
        let lower = query.to_lowercase();
        let mut matches: Vec<String> = self
            .file_cache
            .iter()
            .filter(|path| lower.is_empty() || path.to_lowercase().contains(&lower))
            .cloned()
            .collect();
        matches.sort_by_key(|path| {
            let lower_path = path.to_lowercase();
            (
                !lower_path.starts_with(&lower),
                !Path::new(path)
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().to_lowercase().starts_with(&lower)),
                path.len(),
                path.clone(),
            )
        });
        matches.truncate(8);
        self.suggestions = matches;
        self.suggestion_index = 0;
    }

    fn accept_suggestion(&mut self) {
        if self.suggestions.is_empty() {
            return;
        }
        let Some((start, _)) = self.at_token() else {
            return;
        };
        let choice =
            self.suggestions[self.suggestion_index.min(self.suggestions.len() - 1)].clone();
        self.input.truncate(start);
        self.cursor = start;
        for ch in std::iter::once('@').chain(choice.chars()) {
            self.input.insert(self.cursor, ch);
            self.cursor += 1;
        }
        if !choice.ends_with('/') {
            self.input.insert(self.cursor, ' ');
            self.cursor += 1;
        }
        self.suggestions.clear();
    }

    fn save_history(&self) {
        if let Some(parent) = self.history_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let start = self.history.len().saturating_sub(200);
        let _ = std::fs::write(&self.history_path, self.history[start..].join("\n"));
    }

    fn abort_turn(&mut self) {
        if let Some(handle) = self.abort.take() {
            handle.abort();
            self.busy = false;
            self.status = "Idle".to_owned();
            self.flush_streaming();
            self.push_info("Turn aborted.");
        }
    }

    fn spawn_turn(&mut self, text: String) {
        self.spawn_turn_with_images(text, Vec::new());
    }

    fn spawn_turn_with_images(&mut self, text: String, images: Vec<String>) {
        let host = self.host.clone();
        let session_id = self.session_id.clone();
        let tx = self.tx.clone();
        self.busy = true;
        self.status = "Working".to_owned();
        self.scroll_back = 0;
        let task = tokio::spawn(async move {
            let emitter_tx = tx.clone();
            let emitter = Arc::new(move |event: GeneralEvent| {
                let _ = emitter_tx.send(UiMsg::Host(event));
            });
            let result = host
                .send_message_with_images(&session_id, &text, images, emitter)
                .await;
            let _ = tx.send(UiMsg::Finished(Box::new(result)));
        });
        self.abort = Some(task.abort_handle());
    }

    fn attach_image_path(&mut self, value: &str) -> bool {
        self.attach_image_paths(value)
    }

    fn attach_image_paths(&mut self, value: &str) -> bool {
        let mut candidates = parse_dropped_paths(value);
        if candidates.is_empty() {
            return false;
        }
        for candidate in &mut candidates {
            if let Some(rest) = candidate.strip_prefix("file://") {
                *candidate = rest.to_owned();
            }
        }
        let mut resolved = Vec::new();
        for value in candidates {
            if !is_image_path(&value) {
                return false;
            }
            let path = if Path::new(&value).is_absolute() {
                PathBuf::from(&value)
            } else {
                self.cwd.join(&value)
            };
            if !path.is_file() {
                return false;
            }
            resolved.push(path.display().to_string());
        }
        if self.attachments.len() + resolved.len() > 8 {
            self.push_info("At most 8 images can be attached to one message.");
            return true;
        }
        let names: Vec<String> = resolved
            .iter()
            .map(|path| {
                Path::new(path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.clone())
            })
            .collect();
        self.attachments.extend(resolved);
        self.push_info(format!("Attached image(s): {}", names.join(", ")));
        true
    }

    fn paste_clipboard_image(&mut self) {
        if self.attachments.len() >= 8 {
            self.push_info("At most 8 images can be attached to one message.");
            return;
        }
        match clipboard_image() {
            Some(data) => {
                self.attachments.push(data);
                self.push_info("Attached image from the system clipboard.");
            }
            None => self.push_info(
                "No image on the clipboard (take a screenshot to the clipboard or use /attach PATH).",
            ),
        }
    }

    fn selection_copy(&mut self) {
        let Some(((mut r1, mut c1), (mut r2, mut c2))) = self.selection else {
            return;
        };
        if (r1, c1) > (r2, c2) {
            std::mem::swap(&mut r1, &mut r2);
            std::mem::swap(&mut c1, &mut c2);
        }
        let mut out = String::new();
        for row in r1..=r2 {
            let Some(cells) = self.chat_cells.get(row as usize) else {
                continue;
            };
            let start = if row == r1 { c1 as usize } else { 0 };
            let end = if row == r2 {
                c2 as usize
            } else {
                cells.len().saturating_sub(1)
            };
            let mut line = String::new();
            for cell in cells.iter().skip(start).take(end.saturating_sub(start) + 1) {
                line.push_str(cell);
            }
            out.push_str(line.trim_end());
            if row != r2 {
                out.push('\n');
            }
        }
        let out = out.trim().to_owned();
        if !out.is_empty() && copy_to_clipboard(&out) {
            self.push_info(format!("Copied selection ({} chars).", out.chars().count()));
        }
    }

    fn handle_mouse(&mut self, mouse: MouseEvent) {
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.scroll_back = self.scroll_back.saturating_add(3);
                self.selection = None;
            }
            MouseEventKind::ScrollDown => {
                self.scroll_back = self.scroll_back.saturating_sub(3);
                self.selection = None;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let rect = self.chat_rect;
                if mouse.column >= rect.x
                    && mouse.column < rect.x + rect.width
                    && mouse.row >= rect.y
                    && mouse.row < rect.y + rect.height
                {
                    let point = (mouse.row - rect.y, mouse.column - rect.x);
                    self.selection = Some((point, point));
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some((start, _)) = self.selection {
                    let rect = self.chat_rect;
                    let row = mouse
                        .row
                        .saturating_sub(rect.y)
                        .min(rect.height.saturating_sub(1));
                    let col = mouse
                        .column
                        .saturating_sub(rect.x)
                        .min(rect.width.saturating_sub(1));
                    self.selection = Some((start, (row, col)));
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some((start, _)) = self.selection {
                    let rect = self.chat_rect;
                    let row = mouse
                        .row
                        .saturating_sub(rect.y)
                        .min(rect.height.saturating_sub(1));
                    let col = mouse
                        .column
                        .saturating_sub(rect.x)
                        .min(rect.width.saturating_sub(1));
                    self.selection = Some((start, (row, col)));
                    self.selection_copy();
                    self.selection = None;
                }
            }
            _ => {}
        }
    }

    async fn finish_context_edit(&mut self, path: &Path, status: std::process::ExitStatus) {
        let text = std::fs::read_to_string(path);
        let _ = std::fs::remove_file(path);
        if !status.success() {
            self.push_info("Editor did not exit cleanly; the context is unchanged.");
            return;
        }
        let text = match text {
            Ok(text) => text,
            Err(error) => {
                self.push_info(format!("Could not read the edited context: {error}"));
                return;
            }
        };
        let document: serde_json::Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(error) => {
                self.push_info(format!("Context file is not valid JSON: {error}"));
                return;
            }
        };
        let body = serde_json::json!({
            "action": "replace_state",
            "state": document.get("state").cloned().unwrap_or(serde_json::Value::Null),
            "prompt": document.get("prompt").cloned().unwrap_or(serde_json::Value::Null),
        });
        match self.host.context_action(&self.session_id, &body).await {
            Ok(detail) => {
                let count = detail["items"].as_array().map_or(0, Vec::len);
                self.push_info(format!("Context updated ({count} items)."));
            }
            Err(error) => self.push_info(format!("Context edit was rejected: {error}")),
        }
    }

    async fn submit(&mut self) {
        let text = self.expanded_input();
        let trimmed = text.trim().to_owned();
        if self.login.is_some() {
            self.finish_login(trimmed).await;
            return;
        }
        if self.vim && self.vim_normal {
            return;
        }
        if trimmed.is_empty() && self.attachments.is_empty() {
            return;
        }
        if self.busy {
            if !self.attachments.is_empty() {
                self.push_info("Finish or cancel the current turn before sending images.");
                return;
            }
            if self.host.enqueue_message(&self.session_id, &trimmed) {
                self.input.clear();
                self.cursor = 0;
                self.suggestions.clear();
                self.push_info(format!("Queued for the next model step: {trimmed}"));
            }
            return;
        }
        self.input.clear();
        self.pastes.clear();
        self.cursor = 0;
        self.history_pos = None;
        self.suggestions.clear();
        if !trimmed.is_empty() && self.history.last() != Some(&trimmed) {
            self.history.push(trimmed.clone());
            self.save_history();
        }
        if trimmed.starts_with('/') {
            self.command(&trimmed).await;
        } else if trimmed.starts_with('!') {
            let command = trimmed.trim_start_matches('!').trim().to_owned();
            match self.host.run_shell(&self.cwd, &command).await {
                Ok(output) => self.push_info(if output.trim().is_empty() {
                    format!("! {command} (no output)")
                } else {
                    format!("! {command}\n{}", output.trim_end())
                }),
                Err(error) => self.push_info(format!("! {command} failed: {error}")),
            }
        } else {
            let images = std::mem::take(&mut self.attachments);
            self.spawn_turn_with_images(trimmed, images);
        }
    }

    async fn finish_login(&mut self, key: String) {
        let Some(prompt) = self.login.take() else {
            return;
        };
        self.input.clear();
        self.cursor = 0;
        let key = if key.is_empty()
            && prompt.provider == ProviderKind::Chat
            && prompt
                .api_base
                .as_deref()
                .is_some_and(|base| base.contains("127.0.0.1:11434"))
        {
            "local".to_owned()
        } else {
            key
        };
        if key.trim().is_empty() {
            self.push_info("No key given; nothing was saved.");
            return;
        }
        match self.host.save_key(&prompt.env, &key) {
            Ok(()) => {
                let model = if prompt.model.is_empty() {
                    self.meta.model.clone()
                } else {
                    prompt.model.clone()
                };
                let _ = self.host.configure(|config| {
                    config.provider = prompt.provider;
                    config.model = model.clone();
                    config.api_key_env = Some(prompt.env.clone());
                    config.api_base = prompt.api_base.clone();
                    config.auth.clear();
                });
                let _ = self
                    .host
                    .update_session_config(&self.session_id, |config| {
                        config.provider = prompt.provider;
                        config.model = model.clone();
                        config.api_key_env = Some(prompt.env.clone());
                        config.api_base = prompt.api_base.clone();
                    })
                    .await;
                self.meta.provider = prompt.provider.as_str().to_owned();
                self.meta.model = model.clone();
                self.push_info(format!(
                    "Saved {} in {} (0600). This session now uses {} with {}.",
                    prompt.env,
                    self.host.auth_path().display(),
                    prompt.provider.as_str(),
                    model
                ));
            }
            Err(error) => self.push_info(format!("Could not save key: {error}")),
        }
    }

    async fn command(&mut self, text: &str) {
        let mut parts = text.splitn(2, char::is_whitespace);
        let command = match parts.next().unwrap_or("") {
            "/branch" => "/fork",
            "/clear" => "/new",
            other => other,
        };
        let argument = parts.next().unwrap_or("").trim();
        match command {
            "/quit" | "/exit" => self.quit = true,
            "/help" => self.push_info(
                "Commands:\n  /help /clear /new /model NAME /provider NAME /effort LEVEL\n  /sessions [/resume ID] /rename TITLE /export [FILE] /fork /context /compact\n  /diff [all|PATH] /undo /rewind /copy [N|code] /status /usage /skills /mcp [NAME]\n  /theme dark|light  /vim on|off  /login [service]  /logout\n  /quit\nKeys: Enter send · Alt+Enter newline · Ctrl-C/Esc abort · Ctrl-D quit · Ctrl-O expand tools · PageUp/PageDown/mouse scroll · Ctrl-V clipboard image · drag mouse to copy · Tab completes @files",
            ),
            "/clear" => self.entries.clear(),
            "/new" => match self.host.create_session(&self.cwd, None).await {
                Ok(view) => {
                    self.session_id = view.meta.id.clone();
                    self.meta = view.meta;
                    self.entries.clear();
                    self.flush_streaming();
                    self.push_info("Started a new session.");
                }
                Err(error) => self.push_info(format!("Could not create session: {error}")),
            },
            "/model" => {
                if argument.is_empty() {
                    let provider = self.host.config().provider;
                    let known = GeneralHost::known_models(provider);
                    let list = if known.is_empty() {
                        format!("Model: {}", self.meta.model)
                    } else {
                        format!(
                            "Model: {} · available: {}",
                            self.meta.model,
                            known.join(", ")
                        )
                    };
                    self.push_info(list);
                } else {
                    match self.host.configure(|config| config.model = argument.to_owned()) {
                        Ok(config) => {
                            let _ = self
                                .host
                                .update_session_config(&self.session_id, |session| {
                                    session.model = config.model.clone();
                                })
                                .await;
                            self.meta.model = config.model.clone();
                            self.push_info(format!("Model set to {}.", self.meta.model));
                        }
                        Err(error) => self.push_info(format!("Could not set model: {error}")),
                    }
                }
            }
            "/provider" => {
                if let Some(provider) = ProviderKind::parse(argument) {
                    let model = provider.default_model().to_owned();
                    match self.host.configure(|config| {
                        config.provider = provider;
                        config.model = model.clone();
                        config.api_key_env = Some(provider.default_key_env().to_owned());
                    }) {
                        Ok(config) => {
                            let _ = self
                                .host
                                .update_session_config(&self.session_id, |session| {
                                    session.provider = provider;
                                    session.model = config.model.clone();
                                    session.api_key_env =
                                        Some(provider.default_key_env().to_owned());
                                })
                                .await;
                            self.meta.provider = config.provider.as_str().to_owned();
                            self.meta.model = config.model.clone();
                            self.push_info(format!(
                                "Provider set to {} ({}).",
                                config.provider.as_str(),
                                config.model
                            ));
                        }
                        Err(error) => self.push_info(format!("Could not set provider: {error}")),
                    }
                } else {
                    self.push_info(
                        "Use /provider openai-responses, deepseek, anthropic, openai-chat or vertex.",
                    );
                }
            }
            "/effort" => {
                if matches!(argument, "low" | "medium" | "high") {
                    match self.host.configure(|config| config.reasoning = argument.to_owned()) {
                        Ok(config) => {
                            let _ = self
                                .host
                                .update_session_config(&self.session_id, |session| {
                                    session.reasoning = config.reasoning.clone();
                                })
                                .await;
                            self.push_info(format!("Reasoning effort: {}.", config.reasoning))
                        }
                        Err(error) => self.push_info(format!("Could not set effort: {error}")),
                    }
                } else if argument.is_empty() {
                    self.push_info(format!(
                        "Reasoning effort: {}",
                        self.host.config().reasoning
                    ));
                } else {
                    self.push_info("Use /effort low, /effort medium or /effort high.");
                }
            }
            "/sessions" => match self.host.list_sessions().await {
                Ok(items) => {
                    let mut lines = vec!["Saved sessions:".to_owned()];
                    for meta in items {
                        lines.push(format!(
                            "  {}  {}  {}  {}",
                            short_id(&meta.id),
                            meta.model,
                            if meta.title.is_empty() { "(untitled)" } else { &meta.title },
                            meta.cwd
                        ));
                    }
                    self.push_info(lines.join("\n"));
                }
                Err(error) => self.push_info(format!("Could not list sessions: {error}")),
            },
            "/resume" => {
                if argument.is_empty() {
                    self.push_info("Usage: /resume SESSION_ID");
                } else {
                    match self.host.list_sessions().await {
                        Ok(items) => {
                            let matches: Vec<&SessionMeta> = items
                                .iter()
                                .filter(|meta| meta.id.starts_with(argument))
                                .collect();
                            match matches.as_slice() {
                                [meta] => match self.host.session(&meta.id).await {
                                    Ok(view) => {
                                        self.session_id = view.meta.id.clone();
                                        self.meta = view.meta;
                                        self.cwd = PathBuf::from(&self.meta.cwd);
                                        self.entries = parse_entries(&view.transcript);
                                        self.file_cache = collect_files(&self.cwd);
                                        self.flush_streaming();
                                        self.push_info(format!("Resumed session {}.", short_id(&self.session_id)));
                                    }
                                    Err(error) => self.push_info(format!("Could not resume: {error}")),
                                },
                                [] => self.push_info(format!("No session matches {argument:?}.")),
                                _ => self.push_info("Ambiguous session prefix; use more characters."),
                            }
                        }
                        Err(error) => self.push_info(format!("Could not list sessions: {error}")),
                    }
                }
            }
            "/rename" => {
                if argument.is_empty() {
                    self.push_info("Usage: /rename TITLE");
                } else {
                    match self.host.rename_session(&self.session_id, argument).await {
                        Ok(view) => {
                            self.meta = view.meta;
                            self.push_info(format!("Renamed to {}.", self.meta.title));
                        }
                        Err(error) => self.push_info(format!("Rename failed: {error}")),
                    }
                }
            }
            "/export" => {
                let path = if argument.is_empty() {
                    self.cwd
                        .join(format!("jeeves-{}.html", short_id(&self.session_id)))
                } else {
                    PathBuf::from(argument)
                };
                let markdown = path
                    .extension()
                    .and_then(|value| value.to_str())
                    .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown"));
                let result = if markdown {
                    match self.host.session(&self.session_id).await {
                        Ok(view) => Ok(export_markdown(&view)),
                        Err(error) => Err(error),
                    }
                } else {
                    super::export_html(&self.host, &self.session_id).await
                };
                match result.and_then(|text| {
                    std::fs::write(&path, text).map_err(|error| error.to_string())
                }) {
                    Ok(()) => self.push_info(format!("Exported to {}", path.display())),
                    Err(error) => self.push_info(format!("Export failed: {error}")),
                }
            }
            "/diff" => {
                let (all, path) = if argument.is_empty() {
                    (false, None)
                } else if argument == "all" {
                    (true, None)
                } else {
                    (false, Some(argument))
                };
                match self.host.diff_range(&self.session_id, all, path).await {
                    Ok(diff) => self.push_info(if diff.trim().is_empty() {
                        "No changes recorded for that range.".to_owned()
                    } else {
                        diff
                    }),
                    Err(error) => self.push_info(format!("Diff failed: {error}")),
                }
            }
            "/undo" => match self.host.undo_session(&self.session_id).await {
                Ok(message) => self.push_info(message),
                Err(error) => self.push_info(format!("Undo failed: {error}")),
            },
            "/rewind" => match self.host.rewind_session(&self.session_id).await {
                Ok(view) => {
                    self.meta = view.meta;
                    self.entries = parse_entries(&view.transcript);
                    self.flush_streaming();
                    self.push_info("Rewound the last message and restored the workspace.");
                }
                Err(error) => self.push_info(format!("Rewind failed: {error}")),
            },
            "/copy" => {
                let replies: Vec<String> = self
                    .entries
                    .iter()
                    .rev()
                    .filter_map(|entry| match entry {
                        UiEntry::Assistant(text) => Some(text.clone()),
                        _ => None,
                    })
                    .collect();
                let selected = if argument.eq_ignore_ascii_case("code") {
                    replies.first().and_then(|text| {
                        let mut inside = false;
                        let mut block = String::new();
                        for line in text.lines() {
                            if line.trim_start().starts_with("```") {
                                if inside {
                                    return Some(block.trim_end().to_owned());
                                }
                                inside = true;
                                continue;
                            }
                            if inside {
                                block.push_str(line);
                                block.push('\n');
                            }
                        }
                        None
                    })
                } else if let Ok(index) = argument.parse::<usize>() {
                    if index >= 1 {
                        replies.get(index - 1).cloned()
                    } else {
                        None
                    }
                } else if argument.is_empty() {
                    replies.first().cloned()
                } else {
                    None
                };
                let label = if argument.is_empty() {
                    "the last reply".to_owned()
                } else if argument.eq_ignore_ascii_case("code") {
                    "the last code block".to_owned()
                } else {
                    format!("reply {argument}")
                };
                match selected {
                    Some(text) if !text.trim().is_empty() && copy_to_clipboard(&text) => {
                        self.push_info(format!(
                            "Copied {label} ({} characters).",
                            text.chars().count()
                        ));
                    }
                    Some(text) if text.trim().is_empty() => {
                        self.push_info(format!("{label} is empty."));
                    }
                    Some(_) => self.push_info(
                        "Could not reach a clipboard command (pbcopy/xclip/wl-copy).",
                    ),
                    None => self.push_info(format!(
                        "Nothing to copy for {label} (use /copy, /copy N or /copy code)."
                    )),
                }
            }
            "/status" => {
                let config = self.host.config();
                let env = config
                    .api_key_env
                    .clone()
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| config.provider.default_key_env().to_owned());
                let saved = self.host.saved_keys().iter().any(|name| name == &env);
                let env_set = std::env::var(&env).ok().is_some_and(|value| !value.trim().is_empty());
                self.push_info(format!(
                    "Status\n  session: {} ({})\n  workspace: {}\n  provider: {} · model: {} · effort: {}\n  api_base: {}\n  key {env}: {}\n  cost: {}",
                    short_id(&self.session_id),
                    self.meta.title,
                    self.cwd.display(),
                    config.provider.as_str(),
                    config.model,
                    config.reasoning,
                    config.api_base.as_deref().unwrap_or("(default)"),
                    if env_set { "environment" } else if saved { "saved" } else { "missing" },
                    if self.meta.cost_known {
                        format!("${:.4}", self.meta.cost_usd)
                    } else {
                        "unknown pricing".to_owned()
                    }
                ));
            }
            "/usage" => {
                self.push_info(format!(
                    "This session: {} model calls · {} input ({} cached) · {} output tokens · {}",
                    self.meta.model_calls,
                    self.meta.input_tokens,
                    self.meta.cached_tokens,
                    self.meta.output_tokens,
                    if self.meta.cost_known {
                        format!("estimated ${:.4}", self.meta.cost_usd)
                    } else {
                        "cost unknown for this model".to_owned()
                    }
                ));
            }
            "/skills" => {
                let mut lines = Vec::new();
                for name in ["AGENTS.override.md", "AGENTS.md"] {
                    let path = self.cwd.join(name);
                    if path.is_file() {
                        lines.push(format!("Project instructions: {}", path.display()));
                        break;
                    }
                }
                for dir in [
                    self.cwd.join(".jeeves").join("skills"),
                    self.cwd.join(".agents").join("skills"),
                ] {
                    if let Ok(entries) = std::fs::read_dir(dir) {
                        for entry in entries.flatten() {
                            if entry.path().join("SKILL.md").is_file() {
                                lines.push(format!("Skill: {}", entry.file_name().to_string_lossy()));
                            }
                        }
                    }
                }
                let commands = self.cwd.join(".jeeves").join("commands");
                if let Ok(entries) = std::fs::read_dir(commands) {
                    for entry in entries.flatten() {
                        if entry.path().extension().and_then(|ext| ext.to_str()) == Some("md") {
                            lines.push(format!(
                                "Command: /{}",
                                entry.path().file_stem().unwrap_or_default().to_string_lossy()
                            ));
                        }
                    }
                }
                if lines.is_empty() {
                    lines.push("No AGENTS.md, project skills or commands found.".to_owned());
                }
                self.push_info(lines.join("\n"));
            }
            "/mcp" => {
                match self.host.mcp_list() {
                    Ok(servers) if servers.is_empty() => {
                        self.push_info("No MCP servers configured. Add one with `agent-general mcp add NAME -- COMMAND ...`.");
                    }
                    Ok(servers) => {
                        if let Some((name, _)) = servers.iter().find(|(name, _)| name == argument) {
                            match self.host.mcp_tools(name, None).await {
                                Ok(result) => {
                                    let tools = result["tools"]
                                        .as_array()
                                        .cloned()
                                        .unwrap_or_default();
                                    let mut lines = vec![format!("MCP {name} tools:")];
                                    for tool in tools {
                                        lines.push(format!(
                                            "  {}  {}",
                                            tool["name"].as_str().unwrap_or(""),
                                            tool["description"]
                                                .as_str()
                                                .unwrap_or("")
                                                .lines()
                                                .next()
                                                .unwrap_or("")
                                        ));
                                    }
                                    if lines.len() == 1 {
                                        lines.push("  (no tools)".to_owned());
                                    }
                                    self.push_info(lines.join("\n"));
                                }
                                Err(error) => self.push_info(format!("MCP {name} failed: {error}")),
                            }
                        } else {
                            let mut lines = vec!["MCP servers (use /mcp NAME for tools):".to_owned()];
                            for (name, server) in servers {
                                let target = if let Some(url) = server.url {
                                    url
                                } else {
                                    format!(
                                        "{} {}",
                                        server.command.unwrap_or_default(),
                                        server.args.join(" ")
                                    )
                                };
                                lines.push(format!("  {name}  {}", target.trim()));
                            }
                            self.push_info(lines.join("\n"));
                        }
                    }
                    Err(error) => self.push_info(format!("Could not read MCP config: {error}")),
                }
            }
            "/attach" => {
                if argument.is_empty() {
                    self.push_info("Usage: /attach PATH (PNG, JPEG, GIF or WebP; up to 8 images)");
                } else if !self.attach_image_path(argument) {
                    self.push_info(format!("Image not found or unsupported: {argument}"));
                }
            }
            "/paste-image" => self.paste_clipboard_image(),
            "/compact" => match self.host.compact_session(&self.session_id).await {
                Ok(result) => {
                    if let Ok(view) = self.host.session(&self.session_id).await {
                        self.meta = view.meta;
                    }
                    self.push_info(format!(
                        "Context compacted: {} characters summarized ({} input tokens before).",
                        result["chars"].as_u64().unwrap_or(0),
                        result["tokens_before"].as_u64().unwrap_or(0)
                    ));
                }
                Err(error) => self.push_info(format!("Compaction failed: {error}")),
            },
            "/context" => {
                let window: u64 = std::env::var("JEEVES_CONTEXT_WINDOW")
                    .ok()
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(200_000);
                let used = self.meta.input_tokens;
                let percent = used
                    .saturating_mul(100)
                    .checked_div(window)
                    .unwrap_or(0)
                    .min(100);
                let items = self
                    .host
                    .context_detail(&self.session_id)
                    .await
                    .map(|detail| detail["items"].as_array().map_or(0, Vec::len))
                    .unwrap_or(0);
                self.push_info(format!(
                    "Context: {used} input tokens ({} cached) of ~{window} · {percent}% used · {} output tokens · {} calls · {items} context items · cost {}",
                    self.meta.cached_tokens,
                    self.meta.output_tokens,
                    self.meta.model_calls,
                    if self.meta.cost_known {
                        format!("${:.4}", self.meta.cost_usd)
                    } else {
                        "unknown".to_owned()
                    }
                ));
                match self.host.context_raw(&self.session_id).await {
                    Ok(raw) => {
                        let path = std::env::temp_dir().join(format!(
                            "jeeves-context-{}.json",
                            short_id(&self.session_id)
                        ));
                        match serde_json::to_string_pretty(&raw)
                            .map_err(|error| error.to_string())
                            .and_then(|text| {
                                std::fs::write(&path, text).map_err(|error| error.to_string())
                            }) {
                            Ok(()) => {
                                self.pending_edit = Some(path);
                                self.push_info(
                                    "Opening the model context in $EDITOR; save and quit to apply edits.",
                                );
                            }
                            Err(error) => {
                                self.push_info(format!("Could not write the context file: {error}"))
                            }
                        }
                    }
                    Err(error) => self.push_info(format!("Could not read context: {error}")),
                }
            }
            "/fork" => match self.host.fork_session(&self.session_id).await {
                Ok(view) => {
                    self.session_id = view.meta.id.clone();
                    self.meta = view.meta;
                    self.cwd = PathBuf::from(&self.meta.cwd);
                    self.entries = parse_entries(&view.transcript);
                    self.file_cache = collect_files(&self.cwd);
                    self.flush_streaming();
                    self.push_info(format!("Forked into session {}.", short_id(&self.session_id)));
                }
                Err(error) => self.push_info(format!("Fork failed: {error}")),
            },
            "/thinking" => {
                self.show_thinking = match argument {
                    "on" | "true" | "1" => true,
                    "off" | "false" | "0" => false,
                    "" => !self.show_thinking,
                    other => {
                        self.push_info(format!("Unknown thinking option {other:?}; use on or off."));
                        return;
                    }
                };
                if !self.show_thinking {
                    self.streaming_reason.clear();
                }
                self.push_info(format!(
                    "Reasoning display: {}.",
                    if self.show_thinking { "on" } else { "off" }
                ));
            }
            "/theme" => {
                let current = self.host.config().theme;
                let choice = if argument.is_empty() { current } else { argument.to_owned() };
                self.palette = match choice.as_str() {
                    "light" => LIGHT,
                    "dark" => DARK,
                    "auto" => auto_theme(),
                    other => {
                        self.push_info(format!(
                            "Unknown theme {other:?}; use dark, light or auto."
                        ));
                        return;
                    }
                };
                let _ = self.host.configure(|config| config.theme = choice.clone());
                self.push_info(format!(
                    "Theme: {choice} ({})",
                    if matches!(self.palette.bg, Color::Rgb(248, 250, 252)) {
                        "light"
                    } else {
                        "dark"
                    }
                ));
            }
            "/vim" => {
                self.vim = match argument {
                    "on" | "true" | "1" => true,
                    "off" | "false" | "0" | "" => !self.vim,
                    other => {
                        self.push_info(format!("Unknown vim option {other:?}; use on or off."));
                        return;
                    }
                };
                self.vim_normal = false;
                self.push_info(format!("Vim mode: {}.", if self.vim { "on" } else { "off" }));
            }
            "/login" => {
                let service = if argument.is_empty() { "openai" } else { argument };
                if let Some((provider, env, model, api_base)) = login_service(service) {
                    self.login = Some(LoginPrompt {
                        provider,
                        env: env.to_owned(),
                        model: model.to_owned(),
                        api_base: api_base.map(str::to_owned),
                    });
                    self.input.clear();
                    self.cursor = 0;
                    self.push_info(format!(
                        "Paste or type the {env} API key and press Enter (input is hidden; Esc cancels)."
                    ));
                } else {
                    self.push_info(format!(
                        "Unknown login service {service:?}; use openai, deepseek, anthropic, openrouter, ollama, xai, groq, mistral, gemini or openai-chat."
                    ));
                }
            }
            "/logout" => {
                if matches!(argument, "chatgpt" | "copilot" | "vertex") {
                    match self.host.remove_account(argument) {
                        Ok(true) => {
                            self.push_info(format!("Removed saved {argument} sign-in."));
                            return;
                        }
                        Ok(false) => {
                            self.push_info(format!("No saved {argument} sign-in to remove."));
                            return;
                        }
                        Err(error) => {
                            self.push_info(format!("Logout failed: {error}"));
                            return;
                        }
                    }
                }
                let env = if argument.is_empty() {
                    self.host
                        .config()
                        .api_key_env
                        .unwrap_or_else(|| self.host.config().provider.default_key_env().to_owned())
                } else {
                    login_service(argument)
                        .map(|(_, env, _, _)| env.to_owned())
                        .unwrap_or_else(|| argument.to_owned())
                };
                match self.host.remove_key(&env) {
                    Ok(true) => self.push_info(format!("Removed saved {env}.")),
                    Ok(false) => self.push_info(format!("No saved {env} to remove.")),
                    Err(error) => self.push_info(format!("Logout failed: {error}")),
                }
            }
            other => {
                if let Some(expanded) = self.host.expand_command(&self.cwd, other.trim_start_matches('/'), argument) {
                    self.push_info(format!("Command: {text}"));
                    self.spawn_turn(expanded);
                } else {
                    self.push_info(format!(
                        "Unknown command {other}. Type /help for available commands."
                    ));
                }
            }
        }
    }

    fn refresh_history_search(&mut self) {
        let Some(search) = self.history_search.as_mut() else {
            return;
        };
        let query = search.query.to_lowercase();
        search.matches = self
            .history
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, item)| item.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect();
        search.selected = search.selected.min(search.matches.len().saturating_sub(1));
    }

    fn start_history_search(&mut self) {
        self.history_search = Some(HistorySearch {
            query: String::new(),
            matches: self
                .history
                .iter()
                .enumerate()
                .rev()
                .map(|(index, _)| index)
                .collect(),
            selected: 0,
        });
    }

    fn handle_history_search_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.history_search = None,
            KeyCode::Enter => {
                if let Some(search) = self.history_search.take()
                    && let Some(index) = search.matches.get(search.selected)
                    && let Some(entry) = self.history.get(*index)
                {
                    self.input = entry.chars().collect();
                    self.cursor = self.input.len();
                    self.pastes.clear();
                    self.suggestions.clear();
                }
            }
            KeyCode::Up => {
                if let Some(search) = self.history_search.as_mut() {
                    search.selected = search.selected.saturating_sub(1);
                }
            }
            KeyCode::Down => {
                if let Some(search) = self.history_search.as_mut() {
                    search.selected =
                        (search.selected + 1).min(search.matches.len().saturating_sub(1));
                }
            }
            KeyCode::Char('r') if ctrl => {
                if let Some(search) = self.history_search.as_mut()
                    && !search.matches.is_empty()
                {
                    search.selected = (search.selected + 1) % search.matches.len();
                }
            }
            KeyCode::Backspace => {
                if let Some(search) = self.history_search.as_mut() {
                    search.query.pop();
                }
                self.refresh_history_search();
            }
            KeyCode::Char(ch) if !ctrl => {
                if let Some(search) = self.history_search.as_mut() {
                    search.query.push(ch);
                }
                self.refresh_history_search();
            }
            _ => {}
        }
    }

    fn line_bounds(&self, position: usize) -> (usize, usize) {
        let position = position.min(self.input.len());
        let start = self.input[..position]
            .iter()
            .rposition(|ch| *ch == '\n')
            .map_or(0, |index| index + 1);
        let end = self.input[position..]
            .iter()
            .position(|ch| *ch == '\n')
            .map_or(self.input.len(), |offset| position + offset);
        (start, end)
    }

    fn word_forward(&self, mut position: usize) -> usize {
        let len = self.input.len();
        while position < len && !self.input[position].is_whitespace() {
            position += 1;
        }
        while position < len && self.input[position].is_whitespace() {
            position += 1;
        }
        position
    }

    fn word_end(&self, mut position: usize) -> usize {
        let len = self.input.len();
        while position < len && self.input[position].is_whitespace() {
            position += 1;
        }
        while position + 1 < len && !self.input[position + 1].is_whitespace() {
            position += 1;
        }
        position.min(len)
    }

    fn word_back(&self, mut position: usize) -> usize {
        while position > 0 && self.input[position - 1].is_whitespace() {
            position -= 1;
        }
        while position > 0 && !self.input[position - 1].is_whitespace() {
            position -= 1;
        }
        position
    }

    fn delete_range(&mut self, start: usize, end: usize) -> String {
        let start = start.min(self.input.len());
        let end = end.min(self.input.len()).max(start);
        let removed: String = self.input.drain(start..end).collect();
        self.cursor = start.min(self.input.len());
        removed
    }

    fn handle_normal_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        if let Some(pending) = self.vim_pending.take() {
            match (pending, key.code) {
                ('d', KeyCode::Char('d')) => {
                    let (start, end) = self.line_bounds(self.cursor);
                    let delete_end = if end < self.input.len() { end + 1 } else { end };
                    self.register = self.delete_range(start, delete_end);
                }
                ('d', KeyCode::Char('w')) => {
                    let end = self.word_forward(self.cursor);
                    self.register = self.delete_range(self.cursor, end);
                }
                ('d', KeyCode::Char('e')) => {
                    let end = self.word_end(self.cursor) + 1;
                    self.register = self.delete_range(self.cursor, end);
                }
                ('d', KeyCode::Char('$')) => {
                    let (_, end) = self.line_bounds(self.cursor);
                    self.register = self.delete_range(self.cursor, end);
                }
                ('y', KeyCode::Char('y')) => {
                    let (start, end) = self.line_bounds(self.cursor);
                    self.register = self.input[start..end].iter().collect();
                }
                ('y', KeyCode::Char('w')) => {
                    let end = self.word_forward(self.cursor);
                    self.register = self.input[self.cursor..end].iter().collect();
                }
                ('y', KeyCode::Char('$')) => {
                    let (_, end) = self.line_bounds(self.cursor);
                    self.register = self.input[self.cursor..end].iter().collect();
                }
                ('c', KeyCode::Char('c')) => {
                    let (start, end) = self.line_bounds(self.cursor);
                    let delete_end = if end < self.input.len() { end + 1 } else { end };
                    self.register = self.delete_range(start, delete_end);
                    self.cursor = start.min(self.input.len());
                    self.vim_normal = false;
                }
                ('c', KeyCode::Char('w')) => {
                    let end = self.word_forward(self.cursor);
                    self.register = self.delete_range(self.cursor, end);
                    self.vim_normal = false;
                }
                ('c', KeyCode::Char('$')) => {
                    let (_, end) = self.line_bounds(self.cursor);
                    self.register = self.delete_range(self.cursor, end);
                    self.vim_normal = false;
                }
                ('g', KeyCode::Char('g')) => self.cursor = 0,
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.cursor = self.cursor.saturating_sub(1);
            }
            KeyCode::Char('i') => self.vim_normal = false,
            KeyCode::Char('a') => {
                self.cursor = (self.cursor + 1).min(self.input.len());
                self.vim_normal = false;
            }
            KeyCode::Char('I') => {
                self.cursor = self.line_bounds(self.cursor).0;
                self.vim_normal = false;
            }
            KeyCode::Char('A') => {
                self.cursor = self.line_bounds(self.cursor).1;
                self.vim_normal = false;
            }
            KeyCode::Char('o') => {
                let (_, end) = self.line_bounds(self.cursor);
                self.cursor = end;
                self.input.insert(self.cursor, '\n');
                self.cursor += 1;
                self.vim_normal = false;
            }
            KeyCode::Char('O') => {
                let (start, _) = self.line_bounds(self.cursor);
                self.cursor = start;
                self.input.insert(self.cursor, '\n');
                self.vim_normal = false;
            }
            KeyCode::Char('h') => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Char('l') => self.cursor = (self.cursor + 1).min(self.input.len()),
            KeyCode::Char('0') => self.cursor = self.line_bounds(self.cursor).0,
            KeyCode::Char('$') => self.cursor = self.line_bounds(self.cursor).1,
            KeyCode::Char('w') => {
                self.cursor = self.word_forward(self.cursor).min(self.input.len())
            }
            KeyCode::Char('b') => self.cursor = self.word_back(self.cursor),
            KeyCode::Char('e') => self.cursor = self.word_end(self.cursor),
            KeyCode::Char('G') => self.cursor = self.input.len(),
            KeyCode::Char('g') => self.vim_pending = Some('g'),
            KeyCode::Char('j') => {
                let (start, end) = self.line_bounds(self.cursor);
                if end + 1 < self.input.len() {
                    let column = self.cursor - start;
                    let next_start = end + 1;
                    let next_end = self.input[next_start..]
                        .iter()
                        .position(|ch| *ch == '\n')
                        .map_or(self.input.len(), |offset| next_start + offset);
                    self.cursor = (next_start + column).min(next_end);
                }
            }
            KeyCode::Char('k') => {
                let (start, _) = self.line_bounds(self.cursor);
                if start > 0 {
                    let previous_end = start - 1;
                    let previous_start = self.input[..previous_end]
                        .iter()
                        .rposition(|ch| *ch == '\n')
                        .map_or(0, |index| index + 1);
                    let column = self.cursor - start;
                    self.cursor = (previous_start + column).min(previous_end);
                }
            }
            KeyCode::Char('x') => {
                self.register = self.delete_range(self.cursor, self.cursor + 1);
            }
            KeyCode::Char('X') => {
                if self.cursor > 0 {
                    self.register = self.delete_range(self.cursor - 1, self.cursor);
                }
            }
            KeyCode::Char('d' | 'y' | 'c') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let KeyCode::Char(operator) = key.code {
                    self.vim_pending = Some(operator);
                }
            }
            KeyCode::Char('p') => {
                let position = (self.cursor + 1).min(self.input.len());
                for (offset, ch) in self.register.chars().enumerate() {
                    self.input.insert(position + offset, ch);
                }
                self.cursor = position;
            }
            KeyCode::Char('P') => {
                let position = self.cursor;
                for (offset, ch) in self.register.chars().enumerate() {
                    self.input.insert(position + offset, ch);
                }
            }
            KeyCode::Enter => self.vim_normal = false,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.input.clear();
                self.pastes.clear();
                self.cursor = 0;
                self.vim_normal = false;
            }
            _ => {}
        }
    }

    fn handle_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        if self.history_search.is_some() {
            self.handle_history_search_key(key);
            return;
        }
        if self.login.is_some() {
            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            match key.code {
                KeyCode::Esc => {
                    self.login = None;
                    self.input.clear();
                    self.cursor = 0;
                    self.push_info("Login cancelled.");
                }
                KeyCode::Char('c') if ctrl => {
                    self.login = None;
                    self.input.clear();
                    self.cursor = 0;
                }
                KeyCode::Backspace => self.backspace(),
                KeyCode::Char(ch) if !ctrl => {
                    self.input.insert(self.cursor, ch);
                    self.cursor += 1;
                }
                _ => {}
            }
            return;
        }
        if self.vim && self.vim_normal {
            self.handle_normal_key(key);
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('c') if ctrl => {
                if self.busy {
                    self.abort_turn();
                } else if !self.input.is_empty() {
                    self.input.clear();
                    self.cursor = 0;
                    self.suggestions.clear();
                } else {
                    self.quit = true;
                }
            }
            KeyCode::Char('d') if ctrl => {
                if self.input.is_empty() {
                    self.quit = true;
                } else {
                    self.delete();
                }
            }
            KeyCode::Char('v') if ctrl => self.paste_clipboard_image(),
            KeyCode::Char('o') if ctrl => {
                self.expanded_tools = !self.expanded_tools;
                self.scroll_back = 0;
            }
            KeyCode::Char('l') if ctrl => self.entries.clear(),
            KeyCode::Char('r') if ctrl => {
                if !self.history.is_empty() {
                    self.start_history_search();
                }
            }
            KeyCode::Char('z') if ctrl => {
                self.input.clear();
                self.cursor = 0;
                self.suggestions.clear();
            }
            KeyCode::Esc => {
                if self.busy {
                    self.abort_turn();
                } else if !self.suggestions.is_empty() {
                    self.suggestions.clear();
                } else if !self.input.is_empty() {
                    if self.vim {
                        self.vim_normal = true;
                    } else {
                        self.input.clear();
                        self.cursor = 0;
                    }
                }
            }
            KeyCode::Tab => self.accept_suggestion(),
            KeyCode::Enter if alt || key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.input.insert(self.cursor, '\n');
                self.cursor += 1;
                self.refresh_suggestions();
            }
            KeyCode::Enter => {}
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Left => {
                self.cursor = self.cursor.saturating_sub(1);
                self.refresh_suggestions();
            }
            KeyCode::Right => {
                self.cursor = (self.cursor + 1).min(self.input.len());
                self.refresh_suggestions();
            }
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.input.len(),
            KeyCode::Up if !self.suggestions.is_empty() => {
                self.suggestion_index = self.suggestion_index.saturating_sub(1);
            }
            KeyCode::Down if !self.suggestions.is_empty() => {
                self.suggestion_index =
                    (self.suggestion_index + 1).min(self.suggestions.len().saturating_sub(1));
            }
            KeyCode::Up if self.input.is_empty() && !self.history.is_empty() => {
                let pos = match self.history_pos {
                    Some(0) => 0,
                    Some(current) => current.saturating_sub(1),
                    None => self.history.len() - 1,
                };
                self.history_pos = Some(pos);
                self.input = self.history[pos].chars().collect();
                self.cursor = self.input.len();
            }
            KeyCode::Down if self.history_pos.is_some() => {
                let current = self.history_pos.unwrap_or(0);
                if current + 1 >= self.history.len() {
                    self.history_pos = None;
                    self.input.clear();
                    self.cursor = 0;
                } else {
                    self.history_pos = Some(current + 1);
                    self.input = self.history[current + 1].chars().collect();
                    self.cursor = self.input.len();
                }
            }
            KeyCode::PageUp => self.scroll_back = self.scroll_back.saturating_add(12),
            KeyCode::PageDown => self.scroll_back = self.scroll_back.saturating_sub(12),
            KeyCode::Char(ch) if !ctrl => {
                self.input.insert(self.cursor, ch);
                self.cursor += 1;
                self.refresh_suggestions();
            }
            _ => {}
        }
    }

    fn lines_for_width(&self, width: usize) -> Vec<Line<'static>> {
        let palette = self.palette;
        let mut lines: Vec<Line<'static>> = Vec::new();
        let wrap_width = width.max(12);
        let push_wrapped = |lines: &mut Vec<Line<'static>>,
                            prefix: &'static str,
                            style: Style,
                            text: &str,
                            text_style: Style| {
            for (line_index, raw) in text.split('\n').enumerate() {
                let mut remaining = raw;
                let mut first = line_index == 0;
                loop {
                    let available =
                        wrap_width.saturating_sub(if first { prefix.chars().count() } else { 4 });
                    if remaining.chars().count() <= available || available == 0 {
                        let mut line = Line::default();
                        if first {
                            line.spans.push(Span::styled(prefix.to_owned(), style));
                        } else {
                            line.spans.push(Span::raw("    "));
                        }
                        line.spans
                            .push(Span::styled(remaining.to_owned(), text_style));
                        lines.push(line);
                        break;
                    }
                    let cut = remaining
                        .char_indices()
                        .nth(available)
                        .map(|(index, _)| index)
                        .unwrap_or(remaining.len());
                    let (head, tail) = remaining.split_at(cut);
                    let mut line = Line::default();
                    if first {
                        line.spans.push(Span::styled(prefix.to_owned(), style));
                    } else {
                        line.spans.push(Span::raw("    "));
                    }
                    line.spans.push(Span::styled(head.to_owned(), text_style));
                    lines.push(line);
                    remaining = tail;
                    first = false;
                }
            }
        };
        let base = Style::default().fg(palette.text);
        let render_assistant = |lines: &mut Vec<Line<'static>>, text: &str| {
            let mut first_line = true;
            let mut in_code = false;
            for raw in text.split('\n') {
                let raw = raw.trim_end_matches('\r');
                if raw.trim_start().starts_with("```") {
                    in_code = !in_code;
                    let prefix: &'static str = if first_line { " ● " } else { "   " };
                    lines.push(Line::styled(
                        format!("{prefix}{}", if in_code { "code" } else { "" }),
                        Style::default().fg(palette.dim),
                    ));
                    first_line = false;
                    continue;
                }
                let prefix: &'static str = if first_line {
                    " ● "
                } else if in_code {
                    " │ "
                } else {
                    "   "
                };
                let prefix_style = if in_code {
                    Style::default().fg(palette.dim)
                } else {
                    Style::default()
                        .fg(palette.green)
                        .add_modifier(Modifier::BOLD)
                };
                let style = if in_code {
                    Style::default().fg(palette.accent)
                } else if raw.trim_start().starts_with('#') {
                    Style::default()
                        .fg(palette.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    base
                };
                if raw.trim().is_empty() {
                    lines.push(Line::raw(""));
                } else {
                    push_wrapped(lines, prefix, prefix_style, raw, style);
                }
                first_line = false;
            }
        };
        for entry in &self.entries {
            match entry {
                UiEntry::User(text) => push_wrapped(
                    &mut lines,
                    " › ",
                    Style::default()
                        .fg(palette.accent)
                        .add_modifier(Modifier::BOLD),
                    text,
                    base,
                ),
                UiEntry::Assistant(text) => {
                    render_assistant(&mut lines, text);
                    lines.push(Line::raw(""));
                }
                UiEntry::Reasoning(text) => push_wrapped(
                    &mut lines,
                    " ◌ ",
                    Style::default()
                        .fg(palette.dim)
                        .add_modifier(Modifier::ITALIC),
                    text,
                    Style::default()
                        .fg(palette.dim)
                        .add_modifier(Modifier::ITALIC),
                ),
                UiEntry::Tool {
                    command,
                    status,
                    output,
                    ..
                } => {
                    push_wrapped(
                        &mut lines,
                        " ⚙ ",
                        Style::default().fg(palette.accent),
                        &format!("bash · {command}"),
                        Style::default().fg(palette.accent),
                    );
                    let output_lines: Vec<&str> = output.lines().collect();
                    let max_lines = if self.expanded_tools {
                        200usize
                    } else {
                        14usize
                    };
                    let start = output_lines.len().saturating_sub(max_lines);
                    if start > 0 {
                        lines.push(Line::styled(
                            format!("    … {} earlier lines", start),
                            Style::default().fg(palette.dim),
                        ));
                    }
                    for line in &output_lines[start..] {
                        lines.push(Line::styled(
                            format!("    {line}"),
                            Style::default().fg(palette.dim),
                        ));
                    }
                    lines.push(Line::styled(
                        format!("    [{status}]"),
                        Style::default().fg(if status == "exit 0" || status == "completed" {
                            palette.green
                        } else {
                            palette.yellow
                        }),
                    ));
                }
                UiEntry::Error(message) => push_wrapped(
                    &mut lines,
                    " ! ",
                    Style::default()
                        .fg(palette.red)
                        .add_modifier(Modifier::BOLD),
                    message,
                    Style::default().fg(palette.red),
                ),
                UiEntry::Info(message) => push_wrapped(
                    &mut lines,
                    " · ",
                    Style::default().fg(palette.dim),
                    message,
                    Style::default().fg(palette.dim),
                ),
            }
        }
        if !self.streaming_reason.trim().is_empty() {
            push_wrapped(
                &mut lines,
                " ◌ ",
                Style::default()
                    .fg(palette.dim)
                    .add_modifier(Modifier::ITALIC),
                &self.streaming_reason,
                Style::default()
                    .fg(palette.dim)
                    .add_modifier(Modifier::ITALIC),
            );
        }
        if !self.streaming_text.trim().is_empty() {
            render_assistant(&mut lines, &self.streaming_text);
        }
        lines
    }

    fn draw(&mut self, terminal: &mut Terminal<CrosstermBackend<Stdout>>) -> io::Result<()> {
        let palette = self.palette;
        let spinner = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"][self.spinner % 10];
        let input_text = self.display_input();
        let input_lines: Vec<&str> = input_text.split('\n').collect();
        let total_input_lines = input_lines.len();
        let cursor_index = self.display_char_index();
        let mut cursor_row = 0usize;
        let mut cursor_col = 0usize;
        let mut seen = 0usize;
        for (row, line) in input_lines.iter().enumerate() {
            let count = line.chars().count();
            if cursor_index <= seen + count {
                cursor_row = row;
                cursor_col = cursor_index.saturating_sub(seen);
                break;
            }
            seen += count + 1;
            cursor_row = row;
            cursor_col = count;
        }
        let cursor_line = cursor_row;
        let mut chat_rect_out = Rect::default();
        let completed = terminal.draw(|frame| {
            let area = frame.area();
            frame.render_widget(
                Block::default().style(Style::default().bg(palette.bg).fg(palette.text)),
                area,
            );
            let show_attachments = self.suggestions.is_empty() && !self.attachments.is_empty();
            let suggestion_height = if self.suggestions.is_empty() && !show_attachments {
                0
            } else {
                1
            };
            let history_height = if self.history_search.is_some() { 6 } else { 0 };
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Min(3),
                    Constraint::Length(history_height),
                    Constraint::Length(4),
                    Constraint::Length(suggestion_height),
                    Constraint::Length(1),
                ])
                .split(area);
            let header = chunks[0];
            let chat = chunks[1];
            let history_area = chunks[2];
            let input_area = chunks[3];
            let suggestion_area = chunks[4];
            let footer = chunks[5];
            if let Some(search) = &self.history_search {
                frame.render_widget(Clear, history_area);
                let mut lines = vec![Line::from(Span::styled(
                    format!(
                        " History search: {}_  ({} matches · Enter apply · Esc cancel)",
                        search.query,
                        search.matches.len()
                    ),
                    Style::default().fg(palette.accent),
                ))];
                for (row, index) in search
                    .matches
                    .iter()
                    .skip(search.selected.saturating_sub(2))
                    .take(5)
                    .enumerate()
                {
                    let actual = search.selected.saturating_sub(2) + row;
                    let entry = self
                        .history
                        .get(*index)
                        .map(|text| text.replace('\n', " "))
                        .unwrap_or_default();
                    let selected = actual == search.selected;
                    lines.push(Line::from(Span::styled(
                        format!(" {} {}", if selected { "›" } else { " " }, entry),
                        Style::default().fg(if selected { palette.green } else { palette.dim }),
                    )));
                }
                frame.render_widget(
                    Paragraph::new(Text::from(lines)).block(
                        Block::default()
                            .borders(Borders::ALL)
                            .border_style(Style::default().fg(palette.line))
                            .style(Style::default().bg(palette.panel)),
                    ),
                    history_area,
                );
            }

            let title = if self.meta.title.is_empty() {
                "New session"
            } else {
                &self.meta.title
            };
            let header_lines = vec![
                Line::from(vec![
                    Span::styled(
                        " Jeeves",
                        Style::default()
                            .fg(palette.accent)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        " General",
                        Style::default()
                            .fg(palette.green)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("  {title}"), Style::default().fg(palette.text)),
                ]),
                Line::from(Span::styled(
                    format!(
                        " {} · {}/{} · {}",
                        self.cwd.display(),
                        self.meta.provider,
                        self.meta.model,
                        short_id(&self.session_id)
                    ),
                    Style::default().fg(palette.dim),
                )),
            ];
            frame.render_widget(
                Paragraph::new(Text::from(header_lines)).block(
                    Block::default()
                        .borders(Borders::BOTTOM)
                        .border_style(Style::default().fg(palette.line))
                        .style(Style::default().bg(palette.panel)),
                ),
                header,
            );

            let chat_width = chat.width.saturating_sub(2) as usize;
            let lines = self.lines_for_width(chat_width);
            let total_rows: usize = lines
                .iter()
                .map(|line| {
                    let width: usize = line
                        .spans
                        .iter()
                        .map(|span| span.content.chars().count())
                        .sum();
                    width.div_ceil(chat_width.max(12)).max(1)
                })
                .sum();
            let visible = chat.height.saturating_sub(1) as usize;
            let max_scroll = total_rows.saturating_sub(visible);
            let scroll = max_scroll.saturating_sub(self.scroll_back);
            frame.render_widget(
                Paragraph::new(Text::from(lines))
                    .wrap(Wrap { trim: false })
                    .scroll((scroll.min(u16::MAX as usize) as u16, 0))
                    .style(Style::default().fg(palette.text)),
                chat,
            );

            let input_visible = input_area.height.saturating_sub(2) as usize;
            let top = total_input_lines.saturating_sub(input_visible.max(1));
            let visible_lines: Vec<Line> = if self.login.is_some() {
                vec![Line::from(vec![
                    Span::styled(
                        " › ",
                        Style::default()
                            .fg(palette.accent)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw("•".repeat(self.input.len())),
                ])]
            } else {
                input_lines
                    .iter()
                    .skip(top)
                    .enumerate()
                    .map(|(offset, line)| {
                        let prefix = if offset == 0 && top == 0 {
                            " › "
                        } else {
                            "   "
                        };
                        Line::from(vec![
                            Span::styled(
                                prefix,
                                Style::default()
                                    .fg(palette.accent)
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::raw((*line).to_owned()),
                        ])
                    })
                    .collect()
            };
            frame.render_widget(
                Paragraph::new(Text::from(visible_lines)).block(
                    Block::default()
                        .borders(Borders::TOP)
                        .border_style(Style::default().fg(palette.line))
                        .style(Style::default().bg(palette.panel)),
                ),
                input_area,
            );
            if self.login.is_none() {
                let row_in_view = cursor_line.saturating_sub(top);
                let x = input_area.x
                    + 3
                    + cursor_col.min(input_area.width.saturating_sub(4) as usize) as u16;
                let y = input_area.y + 1 + row_in_view as u16;
                if y < input_area.y + input_area.height {
                    frame.set_cursor_position((x, y));
                }
            }
            if suggestion_height > 0 && show_attachments {
                let names: Vec<String> = self
                    .attachments
                    .iter()
                    .enumerate()
                    .map(|(index, path)| {
                        format!(
                            "{}[{}]",
                            index + 1,
                            if path.starts_with("data:") {
                                "clipboard-image".to_owned()
                            } else {
                                Path::new(path)
                                    .file_name()
                                    .map(|name| name.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| path.clone())
                            }
                        )
                    })
                    .collect();
                let text = format!(" Attached: {}", names.join("  "));
                frame.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        text,
                        Style::default().fg(palette.green),
                    )))
                    .style(Style::default().bg(palette.panel)),
                    suggestion_area,
                );
            } else if suggestion_height > 0 {
                let left = self.suggestion_index.saturating_sub(2);
                let shown: Vec<String> = self
                    .suggestions
                    .iter()
                    .enumerate()
                    .skip(left)
                    .take(4)
                    .map(|(index, path)| {
                        if index == self.suggestion_index {
                            format!("[{path}]")
                        } else {
                            path.clone()
                        }
                    })
                    .collect();
                let text = format!(
                    " Tab: {} ({}/{})",
                    shown.join("  "),
                    self.suggestion_index + 1,
                    self.suggestions.len()
                );
                frame.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        text,
                        Style::default().fg(palette.accent),
                    )))
                    .style(Style::default().bg(palette.panel)),
                    suggestion_area,
                );
            }

            let footer_line = if let Some(login) = &self.login {
                Line::from(Span::styled(
                    format!(" API key for {} · Enter save · Esc cancel", login.env),
                    Style::default().fg(palette.accent),
                ))
            } else if self.busy {
                Line::from(Span::styled(
                    format!(
                        " {spinner} {} · Enter queues · Ctrl-C/Esc cancel",
                        self.status
                    ),
                    Style::default().fg(palette.accent),
                ))
            } else if self.vim && self.vim_normal {
                Line::from(Span::styled(
                    " -- NORMAL -- · i/a type · h/l/0/$ move · x delete · Esc insert",
                    Style::default().fg(palette.yellow),
                ))
            } else if self.scroll_back > 0 {
                Line::from(Span::styled(
                    format!(
                        " scrolled {} lines · PageDown to return · Ctrl-D quit",
                        self.scroll_back
                    ),
                    Style::default().fg(palette.dim),
                ))
            } else {
                Line::from(Span::styled(
                    " Enter send · Alt+Enter newline · Tab @file · / commands · Ctrl-D quit",
                    Style::default().fg(palette.dim),
                ))
            };
            frame.render_widget(
                Paragraph::new(footer_line).style(Style::default().bg(palette.panel)),
                footer,
            );
            if let Some(((mut r1, mut c1), (mut r2, mut c2))) = self.selection
                && chat.width > 0
                && chat.height > 0
            {
                if (r1, c1) > (r2, c2) {
                    std::mem::swap(&mut r1, &mut r2);
                    std::mem::swap(&mut c1, &mut c2);
                }
                for row in r1..=r2.min(chat.height.saturating_sub(1)) {
                    let start = if row == r1 { c1 } else { 0 };
                    let end = if row == r2 {
                        c2
                    } else {
                        chat.width.saturating_sub(1)
                    };
                    if start <= end && start < chat.width {
                        let width = end.min(chat.width.saturating_sub(1)) - start + 1;
                        frame.buffer_mut().set_style(
                            Rect {
                                x: chat.x + start,
                                y: chat.y + row,
                                width,
                                height: 1,
                            },
                            Style::default().bg(
                                if matches!(palette.bg, Color::Rgb(248, 250, 252)) {
                                    Color::Rgb(190, 218, 242)
                                } else {
                                    Color::Rgb(43, 73, 102)
                                },
                            ),
                        );
                    }
                }
            }
            chat_rect_out = chat;
        })?;
        let mut cells = Vec::new();
        for row in 0..chat_rect_out.height {
            let mut line = Vec::new();
            for col in 0..chat_rect_out.width {
                let symbol = completed
                    .buffer
                    .cell((chat_rect_out.x + col, chat_rect_out.y + row))
                    .map(|cell| cell.symbol().to_owned())
                    .unwrap_or_default();
                line.push(symbol);
            }
            cells.push(line);
        }
        self.chat_rect = chat_rect_out;
        self.chat_cells = cells;
        Ok(())
    }
}

fn export_markdown(view: &agent_local::GeneralSessionView) -> String {
    let mut out = format!("# {}\n\n", view.meta.title);
    for entry in &view.transcript {
        match entry {
            TranscriptEntry::User { text } => out.push_str(&format!("## User\n\n{text}\n\n")),
            TranscriptEntry::Assistant { text } => {
                out.push_str(&format!("## General\n\n{text}\n\n"))
            }
            TranscriptEntry::Tool {
                command,
                status,
                output,
                ..
            } => out.push_str(&format!(
                "```console\n$ {command}\n[{status}]\n{output}\n```\n\n"
            )),
            TranscriptEntry::Error { message } => out.push_str(&format!("> Error: {message}\n\n")),
            TranscriptEntry::Compaction { note } => out.push_str(&format!("> Note: {note}\n\n")),
            TranscriptEntry::Shell {
                command,
                output,
                rc,
                shared,
            } => out.push_str(&format!(
                "```console\n$ !{command}\n{output}\n[rc {} · {}]\n```\n\n",
                rc.map_or_else(|| "signal".to_owned(), |code| code.to_string()),
                if *shared { "shared" } else { "local" }
            )),
        }
    }
    out
}

pub async fn run(
    host: GeneralHost,
    session_id: String,
    initial: Option<String>,
) -> Result<i32, String> {
    let view = host.session(&session_id).await?;
    let cwd = PathBuf::from(&view.meta.cwd);
    let history_path = host.general_dir().join("tui-history");
    let history: Vec<String> = std::fs::read_to_string(&history_path)
        .map(|text| {
            text.lines()
                .filter(|line| !line.trim().is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let file_cache = collect_files(&cwd);
    let palette = match host.config().theme.as_str() {
        "light" => LIGHT,
        "auto" => auto_theme(),
        _ => DARK,
    };
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut app = App {
        host,
        session_id,
        meta: view.meta,
        cwd,
        entries: parse_entries(&view.transcript),
        streaming_text: String::new(),
        streaming_reason: String::new(),
        input: initial.unwrap_or_default().chars().collect(),
        cursor: 0,
        history,
        history_pos: None,
        history_path,
        file_cache,
        suggestions: Vec::new(),
        suggestion_index: 0,
        attachments: Vec::new(),
        scroll_back: 0,
        busy: false,
        status: "Idle".to_owned(),
        abort: None,
        tx,
        quit: false,
        spinner: 0,
        palette,
        login: None,
        vim: false,
        vim_normal: false,
        vim_pending: None,
        register: String::new(),
        pastes: Vec::new(),
        history_search: None,
        selection: None,
        chat_rect: Rect::default(),
        chat_cells: Vec::new(),
        expanded_tools: false,
        show_thinking: true,
        pending_edit: None,
    };
    app.cursor = app.input.len();

    enable_raw_mode().map_err(|error| error.to_string())?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableMouseCapture
    )
    .map_err(|error| error.to_string())?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend).map_err(|error| error.to_string())?;
    let result = async {
        loop {
            while let Ok(message) = rx.try_recv() {
                match message {
                    UiMsg::Host(event) => app.apply_event(event),
                    UiMsg::Finished(result) => {
                        app.abort = None;
                        app.busy = false;
                        app.status = "Idle".to_owned();
                        match *result {
                            Ok(turn) => app.meta = turn.session.meta,
                            Err(message) => {
                                let duplicate = matches!(
                                    app.entries.last(),
                                    Some(UiEntry::Error(last)) if last == &message
                                );
                                if !duplicate {
                                    app.entries.push(UiEntry::Error(message));
                                }
                            }
                        }
                        let queued = app.host.take_queued(&app.session_id);
                        if !queued.is_empty() {
                            app.spawn_turn(queued.join("\n"));
                        }
                    }
                }
            }
            app.draw(&mut terminal).map_err(|error| error.to_string())?;
            if app.quit {
                break;
            }
            if event::poll(Duration::from_millis(30)).map_err(|error| error.to_string())?
                && let Ok(event) = event::read()
            {
                match event {
                    Event::Key(key) => {
                        if key.kind == KeyEventKind::Press
                            && key.code == KeyCode::Enter
                            && !key.modifiers.contains(KeyModifiers::ALT)
                            && !key.modifiers.contains(KeyModifiers::SHIFT)
                            && !key.modifiers.contains(KeyModifiers::CONTROL)
                        {
                            app.submit().await;
                            if let Some(path) = app.pending_edit.take() {
                                let _ = disable_raw_mode();
                                let _ = execute!(
                                    terminal.backend_mut(),
                                    DisableBracketedPaste,
                                    DisableMouseCapture,
                                    LeaveAlternateScreen
                                );
                                let _ = terminal.show_cursor();
                                let editor = std::env::var("VISUAL")
                                    .ok()
                                    .or_else(|| std::env::var("EDITOR").ok())
                                    .filter(|value| !value.trim().is_empty())
                                    .unwrap_or_else(|| "vi".to_owned());
                                let mut parts = editor.split_whitespace();
                                let program = parts.next().unwrap_or("vi");
                                let status = std::process::Command::new(program)
                                    .args(parts)
                                    .arg(&path)
                                    .status();
                                let _ = enable_raw_mode();
                                let _ = execute!(
                                    terminal.backend_mut(),
                                    EnterAlternateScreen,
                                    EnableBracketedPaste,
                                    EnableMouseCapture
                                );
                                let _ = terminal.clear();
                                match status {
                                    Ok(status) => app.finish_context_edit(&path, status).await,
                                    Err(error) => {
                                        let _ = std::fs::remove_file(&path);
                                        app.push_info(format!(
                                            "Could not start the editor {program:?}: {error}"
                                        ));
                                    }
                                }
                            }
                        } else {
                            app.handle_key(key);
                        }
                    }
                    Event::Paste(text) => {
                        let candidate = text.trim();
                        if !app.attach_image_path(candidate) {
                            app.handle_paste(&text);
                        }
                    }
                    Event::Mouse(mouse) => app.handle_mouse(mouse),
                    Event::Resize(_, _) => {
                        let _ = terminal.clear();
                    }
                    _ => {}
                }
            } else if app.busy {
                app.spinner = app.spinner.wrapping_add(1);
            }
        }
        Ok(0)
    }
    .await;

    let _ = disable_raw_mode();
    let _ = execute!(
        terminal.backend_mut(),
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen
    );
    let _ = terminal.show_cursor();
    result
}
