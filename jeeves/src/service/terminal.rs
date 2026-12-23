use super::*;

pub(super) fn split_command_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in line.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        match quote {
            Some(active) if ch == active => quote = None,
            Some(_) => current.push(ch),
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            None => current.push(ch),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

pub(super) struct Terminal {
    pub(super) child: Child,
    pub(super) master: std::fs::File,
    pub(super) output: Arc<Mutex<Vec<u8>>>,
    pub(super) exited: Arc<AtomicBool>,
    pub(super) owner: String,
    pub(super) name: String,
    pub(super) cwd: String,
    pub(super) rows: u16,
    pub(super) cols: u16,
}

impl Terminal {
    pub(super) fn write_input(&mut self, data: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        (&self.master).write_all(data)?;
        (&self.master).flush()
    }

    pub(super) fn resize(&mut self, rows: u16, cols: u16) -> Result<(), String> {
        let rows = rows.clamp(2, 500);
        let cols = cols.clamp(10, 1000);
        rustix::termios::tcsetwinsize(
            &self.master,
            rustix::termios::Winsize {
                ws_row: rows,
                ws_col: cols,
                ws_xpixel: 0,
                ws_ypixel: 0,
            },
        )
        .map_err(|error| error.to_string())?;
        self.rows = rows;
        self.cols = cols;
        Ok(())
    }
}

static TERMINALS: OnceLock<Mutex<HashMap<String, Arc<Mutex<Terminal>>>>> = OnceLock::new();
static NEXT_TERMINAL: AtomicU64 = AtomicU64::new(1);

pub(super) fn terminals() -> &'static Mutex<HashMap<String, Arc<Mutex<Terminal>>>> {
    TERMINALS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn owned_terminal(session: &str, id: &str) -> Option<Arc<Mutex<Terminal>>> {
    let terminals = terminals().lock().ok()?;
    let terminal = terminals.get(id)?;
    let owned = terminal.lock().ok()?.owner == session;
    owned.then(|| terminal.clone())
}

pub(super) fn take_owned_terminal(session: &str, id: &str) -> Option<Arc<Mutex<Terminal>>> {
    let mut terminals = terminals().lock().ok()?;
    let owned = terminals.get(id).is_some_and(|terminal| {
        terminal
            .lock()
            .is_ok_and(|terminal| terminal.owner == session)
    });
    if owned { terminals.remove(id) } else { None }
}

pub(super) fn start_terminal(
    cwd: &Path,
    owner: &str,
    name: Option<&str>,
    rows: u16,
    cols: u16,
    log_path: Option<PathBuf>,
) -> Result<String, String> {
    use std::os::fd::OwnedFd;
    let rows = rows.clamp(2, 500);
    let cols = cols.clamp(10, 1000);
    let opened = nix::pty::openpty(
        Some(&nix::pty::Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        }),
        None,
    )
    .map_err(|error| format!("could not open a terminal: {error}"))?;
    let slave: OwnedFd = opened.slave;
    let duplicate = |fd: &OwnedFd| -> Result<OwnedFd, String> {
        nix::unistd::dup(fd).map_err(|error| format!("could not prepare terminal io: {error}"))
    };
    let stdin = duplicate(&slave)?;
    let stdout = duplicate(&slave)?;
    let stderr = duplicate(&slave)?;
    let mut command = Command::new("/bin/bash");
    command
        .env_clear()
        .envs(crate::shell_environment())
        .arg("-il")
        .current_dir(cwd)
        .env("TERM", "xterm-256color")
        .env("COLORTERM", "truecolor")
        .stdin(Stdio::from(std::fs::File::from(stdin)))
        .stdout(Stdio::from(std::fs::File::from(stdout)))
        .stderr(Stdio::from(std::fs::File::from(stderr)));
    let child = command
        .spawn()
        .map_err(|error| format!("could not start terminal: {error}"))?;
    drop(slave);
    let master = std::fs::File::from(opened.master);
    let mut reader = master
        .try_clone()
        .map_err(|error| format!("could not read terminal: {error}"))?;
    let mut scrollback = Vec::new();
    if let Some(path) = &log_path {
        if let Ok(bytes) = std::fs::read(path) {
            let start = bytes.len().saturating_sub(64 * 1024);
            scrollback.extend_from_slice(&bytes[start..]);
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let output = Arc::new(Mutex::new(scrollback));
    let output_reader = output.clone();
    let exited = Arc::new(AtomicBool::new(false));
    let exited_reader = exited.clone();
    let log_writer = log_path;
    std::thread::spawn(move || {
        let mut buffer = [0u8; 8192];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    if let Ok(mut data) = output_reader.lock() {
                        data.extend_from_slice(&buffer[..count]);
                        if data.len() > 2 * 1024 * 1024 {
                            let excess = data.len() - 2 * 1024 * 1024;
                            data.drain(..excess);
                        }
                    }
                    if let Some(path) = &log_writer {
                        use std::io::Write as _;
                        let _ = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(path)
                            .and_then(|mut file| file.write_all(&buffer[..count]));
                        if std::fs::metadata(path)
                            .map(|meta| meta.len() > 4 * 1024 * 1024)
                            .unwrap_or(false)
                            && let Ok(bytes) = std::fs::read(path)
                        {
                            let start = bytes.len().saturating_sub(2 * 1024 * 1024);
                            let _ = std::fs::write(path, &bytes[start..]);
                        }
                    }
                }
            }
        }
        exited_reader.store(true, Ordering::Relaxed);
    });
    let id = format!("term-{}", NEXT_TERMINAL.fetch_add(1, Ordering::Relaxed));
    terminals()
        .lock()
        .map_err(|_| "terminal state unavailable".to_owned())?
        .insert(
            id.clone(),
            Arc::new(Mutex::new(Terminal {
                child,
                master,
                output,
                exited,
                owner: owner.to_owned(),
                name: name.unwrap_or("Terminal").chars().take(60).collect(),
                cwd: cwd.to_string_lossy().into_owned(),
                rows,
                cols,
            })),
        );
    Ok(id)
}

pub(super) async fn session_route(
    host: &GeneralHost,
    id: &str,
    action: &str,
    request: &Request,
    query: &str,
) -> Vec<u8> {
    match action {
        "shell" => {
            let body = match json_body(request) {
                Ok(body) => body,
                Err(error) => return bad(error),
            };
            let command = body["command"].as_str().unwrap_or("").trim().to_owned();
            if command.is_empty() {
                bad("command is required")
            } else {
                match host.run_shell_command(id, &command, false).await {
                    Ok(result) => ok(result),
                    Err(error) => bad(error),
                }
            }
        }
        "start" => match host.session(id).await {
            Ok(view) if view.meta.shell != ShellMode::Native => {
                bad("Interactive terminals are disabled for restricted sessions.")
            }
            Ok(view) => {
                let cwd = PathBuf::from(&view.meta.cwd);
                let terminal_log = host
                    .general_dir()
                    .join("terminals")
                    .join(format!("{}.log", safe_filename(id)));
                match start_terminal(&cwd, id, None, 30, 100, Some(terminal_log)) {
                    Ok(terminal) => ok(json!({"id": terminal})),
                    Err(error) => bad(error),
                }
            }
            Err(error) => not_found(error),
        },
        "input" => {
            let body = match json_body(request) {
                Ok(body) => body,
                Err(error) => return bad(error),
            };
            let terminal_id = body["id"].as_str().unwrap_or("");
            let data = body["data"].as_str().unwrap_or("");
            match owned_terminal(id, terminal_id) {
                Some(terminal) => match terminal.lock() {
                    Ok(mut terminal) => match terminal.write_input(data.as_bytes()) {
                        Ok(()) => ok(json!({"ok": true})),
                        Err(error) => bad(error.to_string()),
                    },
                    Err(_) => server_error("terminal busy"),
                },
                None => not_found("terminal not found"),
            }
        }
        "history" => match host.session(id).await {
            Ok(_) => {
                let path = host
                    .general_dir()
                    .join("terminals")
                    .join(format!("{}.log", safe_filename(id)));
                let bytes =
                    tokio::task::spawn_blocking(move || std::fs::read(path).unwrap_or_default())
                        .await
                        .unwrap_or_default();
                let start = bytes.len().saturating_sub(512 * 1024);
                ok(json!({
                    "output": String::from_utf8_lossy(&bytes[start..]),
                    "bytes": bytes.len(),
                    "truncated": start > 0,
                }))
            }
            Err(error) => not_found(error),
        },
        "output" => {
            let terminal_id = query_param(query, "id").unwrap_or_default();
            let after: usize = query_param(query, "after")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            match owned_terminal(id, &terminal_id) {
                Some(terminal) => match terminal.lock() {
                    Ok(terminal) => {
                        let data = terminal
                            .output
                            .lock()
                            .map(|data| data.clone())
                            .unwrap_or_default();
                        let start = after.min(data.len());
                        let text = String::from_utf8_lossy(&data[start..]).into_owned();
                        ok(
                            json!({"output": text, "next": data.len(), "exited": terminal.exited.load(Ordering::Relaxed)}),
                        )
                    }
                    Err(_) => server_error("terminal busy"),
                },
                None => not_found("terminal not found"),
            }
        }
        "close" => {
            let body = match json_body(request) {
                Ok(body) => body,
                Err(error) => return bad(error),
            };
            let terminal_id = body["id"].as_str().unwrap_or("");
            if let Some(terminal) = take_owned_terminal(id, terminal_id)
                && let Ok(mut terminal) = terminal.lock()
            {
                let _ = terminal.child.kill();
                let _ = terminal.child.wait();
            }
            ok(json!({"ok": true}))
        }
        _ => not_found("terminal not found"),
    }
}

pub(super) async fn workbench_route(host: &GeneralHost, request: &Request) -> Vec<u8> {
    let body = match json_body(request) {
        Ok(body) => body,
        Err(error) => return bad(error),
    };
    let action = body["action"].as_str().unwrap_or("");
    match action {
        "start" => {
            let session = body["session"].as_str().unwrap_or("");
            match host.session(session).await {
                Ok(view) if view.meta.shell != ShellMode::Native => {
                    bad("Interactive terminals are disabled for restricted sessions.")
                }
                Ok(view) => {
                    let count = terminals().lock().map(|map| map.len()).unwrap_or(0);
                    if count >= 12 {
                        conflict("Close a terminal before opening another (maximum 12).")
                    } else {
                        let cwd = PathBuf::from(&view.meta.cwd);
                        let name = body["name"].as_str();
                        let terminal_log = host
                            .general_dir()
                            .join("terminals")
                            .join(format!("{}.log", safe_filename(session)));
                        match start_terminal(
                            &cwd,
                            session,
                            name,
                            body["rows"].as_u64().unwrap_or(30) as u16,
                            body["cols"].as_u64().unwrap_or(100) as u16,
                            Some(terminal_log),
                        ) {
                            Ok(id) => {
                                if let Some(command) = body["command"]
                                    .as_str()
                                    .filter(|value| !value.trim().is_empty())
                                {
                                    let terminal = terminals()
                                        .lock()
                                        .ok()
                                        .and_then(|map| map.get(&id).cloned());
                                    if let Some(terminal) = terminal
                                        && let Ok(mut terminal) = terminal.lock()
                                    {
                                        let _ = terminal.write_input(
                                            format!("{}\r", command.trim()).as_bytes(),
                                        );
                                    }
                                }
                                ok(json!({
                                    "id": id,
                                    "owner": session,
                                    "name": body["name"].as_str().unwrap_or("Terminal"),
                                    "cwd": cwd.to_string_lossy(),
                                    "rows": body["rows"].as_u64().unwrap_or(30),
                                    "cols": body["cols"].as_u64().unwrap_or(100),
                                    "exited": false,
                                    "exit": null,
                                    "cursor": 0,
                                    "output": "",
                                }))
                            }
                            Err(error) => bad(error),
                        }
                    }
                }
                Err(error) => not_found(error),
            }
        }
        "input" => {
            let session = body["session"].as_str().unwrap_or("");
            let terminal_id = body["id"].as_str().unwrap_or("");
            let text = body["text"].as_str().unwrap_or("");
            match owned_terminal(session, terminal_id) {
                Some(terminal) => match terminal.lock() {
                    Ok(mut terminal) => match terminal.write_input(text.as_bytes()) {
                        Ok(()) => ok(json!({"ok": true})),
                        Err(error) => bad(error.to_string()),
                    },
                    Err(_) => server_error("terminal busy"),
                },
                None => not_found("No such terminal."),
            }
        }
        "resize" => {
            let session = body["session"].as_str().unwrap_or("");
            let terminal_id = body["id"].as_str().unwrap_or("");
            let rows = body["rows"].as_u64().unwrap_or(30) as u16;
            let cols = body["cols"].as_u64().unwrap_or(100) as u16;
            match owned_terminal(session, terminal_id) {
                Some(terminal) => match terminal.lock() {
                    Ok(mut terminal) => match terminal.resize(rows, cols) {
                        Ok(()) => {
                            ok(json!({"ok": true, "rows": terminal.rows, "cols": terminal.cols}))
                        }
                        Err(error) => bad(error),
                    },
                    Err(_) => server_error("terminal busy"),
                },
                None => not_found("No such terminal."),
            }
        }
        "close" => {
            let session = body["session"].as_str().unwrap_or("");
            let terminal_id = body["id"].as_str().unwrap_or("");
            if let Some(terminal) = take_owned_terminal(session, terminal_id)
                && let Ok(mut terminal) = terminal.lock()
            {
                let _ = terminal.child.kill();
                let _ = terminal.child.wait();
            }
            ok(json!({"ok": true}))
        }
        other => bad(format!("unknown terminal action {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_lookup_and_close_require_the_owning_session() {
        let dir = tempfile::tempdir().unwrap();
        let id = start_terminal(dir.path(), "session-a", Some("test"), 24, 80, None).unwrap();
        assert!(owned_terminal("session-a", &id).is_some());
        assert!(owned_terminal("session-b", &id).is_none());
        assert!(take_owned_terminal("session-b", &id).is_none());
        assert!(owned_terminal("session-a", &id).is_some());
        let terminal = take_owned_terminal("session-a", &id).unwrap();
        if let Ok(mut terminal) = terminal.lock() {
            let _ = terminal.child.kill();
            let _ = terminal.child.wait();
        }
        assert!(owned_terminal("session-a", &id).is_none());
    }
}
