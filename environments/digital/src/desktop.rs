//! Local, single-owner IPC. Only a native child gets the two pipe ends.
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Weak};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;

const LIMIT: u64 = 12 * 1024 * 1024;

pub struct Panel {
    _child: Child,
    input: Arc<Mutex<ChildStdin>>,
    output: BufReader<ChildStdout>,
    line: Vec<u8>,
}

/// Can only bring back the existing bar. Never extends the lifetime of a
/// capture or supplies an instruction, grant or review decision.
pub struct Reveal(Weak<Mutex<ChildStdin>>);

impl Reveal {
    pub async fn show(&self) -> io::Result<bool> {
        let Some(pipe) = self.0.upgrade() else {
            return Ok(false);
        };
        pipe.lock()
            .await
            .write_all(b"{\"kind\":\"reveal\"}\n")
            .await?;
        Ok(true)
    }
}

impl Panel {
    pub fn open(executable: &Path) -> io::Result<Self> {
        let mut child = Command::new(executable)
            .kill_on_drop(true)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .envs(
                ["HOME", "TMPDIR", "LANG", "USER"]
                    .into_iter()
                    .filter_map(|name| std::env::var_os(name).map(|value| (name, value))),
            )
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self {
            input: Arc::new(Mutex::new(child.stdin.take().expect("piped stdin"))),
            output: BufReader::new(child.stdout.take().expect("piped stdout")),
            _child: child,
            line: Vec::new(),
        })
    }

    pub fn reveal(&self) -> Reveal {
        Reveal(Arc::downgrade(&self.input))
    }

    pub async fn send(&mut self, line: &[u8]) -> io::Result<()> {
        if line.len() > 128 * 1024 || line.contains(&b'\n') {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut pipe = self.input.lock().await;
        pipe.write_all(line).await?;
        pipe.write_all(b"\n").await
    }

    /// A response may win select! halfway through an incoming interrupt.
    /// read_until keeps the partial bytes in the caller-owned buffer.
    pub async fn receive(&mut self) -> io::Result<Vec<u8>> {
        let left = LIMIT.saturating_sub(self.line.len() as u64);
        (&mut self.output)
            .take(left)
            .read_until(b'\n', &mut self.line)
            .await?;
        if self.line.last() != Some(&b'\n') {
            return Err(if self.line.len() as u64 >= LIMIT {
                io::ErrorKind::InvalidData
            } else {
                io::ErrorKind::UnexpectedEof
            }
            .into());
        }
        Ok(std::mem::take(&mut self.line))
    }
}
