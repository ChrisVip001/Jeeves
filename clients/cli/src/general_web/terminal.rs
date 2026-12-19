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
        .envs(agent_local::shell_environment())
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
