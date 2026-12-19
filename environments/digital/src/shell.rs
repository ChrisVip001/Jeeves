//! One host-selected shell. No provider keys or backend choice in tool arguments.
use crate::{Workspace, native};
use rustix::process::{Pid, Signal, kill_process_group};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
const MAX_OUTPUT: usize = 8 * 1024 * 1024;
const WINDOW_BYTES: u64 = 4_000_000;
const WINDOW_CHARS: usize = 24_000;
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Execution<'a> {
    #[default]
    Sandbox,
    SandboxWith(&'a Path),
    Trusted,
}
impl Execution<'_> {
    pub fn supports_recovery(self) -> bool {
        matches!(self, Self::Sandbox | Self::SandboxWith(_))
    }
}
#[derive(Clone)]
pub(super) enum Driver {
    Sandbox(Option<PathBuf>),
    Trusted,
}
pub struct Shell {
    pub(super) driver: Driver,
    pub(super) path: String,
    pub(super) tools: Vec<&'static str>,
    pub(super) helper_bin: PathBuf,
    pub(super) _helpers: std::sync::Arc<tempfile::TempDir>,
    pub(super) id: String,
    pub(super) timeout: Duration,
    pub on_output: Option<fn(&str, &[u8])>,
}
pub(super) struct Outcome {
    pub status: String,
    pub stdout: String,
    pub stderr: String,
}
struct Group(Option<Pid>);
impl Group {
    fn disarm(&mut self) {
        self.0 = None;
    }
}
impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self.0.take() {
            let _ = kill_process_group(pid, Signal::KILL);
        }
    }
}
/// Run one process group. The deadline includes writing stdin and draining
/// inherited pipes; dropping the future also tears down the group and readers.
pub async fn run_piped(
    mut command: tokio::process::Command,
    input: Option<&[u8]>,
    limit: Duration,
    mut emit: impl FnMut(&'static str, &[u8]) -> io::Result<()> + Send,
) -> io::Result<std::process::ExitStatus> {
    command
        .process_group(0)
        .kill_on_drop(true)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let pid = child
        .id()
        .and_then(|id| Pid::from_raw(id as i32))
        .filter(|id| *id != Pid::INIT)
        .ok_or_else(|| io::Error::other("no process group"))?;
    let mut group = Group(Some(pid));
    let mut stdout = child.stdout.take().expect("stdout pipe");
    let mut stderr = child.stderr.take().expect("stderr pipe");
    let stdin = child.stdin.take();
    let write = async move {
        if let (Some(mut pipe), Some(bytes)) = (stdin, input)
            && let Err(e) = pipe.write_all(bytes).await
            && e.kind() != io::ErrorKind::BrokenPipe
        {
            return Err(e);
        }
        Ok::<_, io::Error>(())
    };
    let read = async {
        let (mut out, mut err) = ([0u8; 8192], [0u8; 8192]);
        let (mut have_out, mut have_err) = (true, true);
        while have_out || have_err {
            tokio::select! {
                result = stdout.read(&mut out), if have_out => {
                    let n = result?;
                    have_out = n!=0;
                    if have_out {emit("stdout",&out[..n])?;}
                }
                result = stderr.read(&mut err), if have_err => {
                    let n = result?;
                    have_err = n!=0;
                    if have_err {emit("stderr",&err[..n])?;}
                }
            }
        }
        Ok::<_, io::Error>(())
    };
    let all = async { tokio::try_join!(write, read, child.wait()) };
    match tokio::time::timeout(limit, all).await {
        Ok(Ok(((), (), exit))) => {
            group.disarm();
            Ok(exit)
        }
        failure => {
            drop(group);
            let _ = child.kill().await;
            Err(match failure {
                Ok(Err(e)) => e,
                _ => io::ErrorKind::TimedOut.into(),
            })
        }
    }
}

impl Shell {
    pub fn open(execution: Execution<'_>) -> io::Result<Self> {
        use Execution::*;
        match execution {
            Sandbox => native::open(false, None),
            SandboxWith(root) => native::open(false, Some(root)),
            Trusted => native::open(true, None),
        }
    }
    pub fn validate_paths(&self, paths: &[&Path]) -> io::Result<()> {
        if let Driver::Sandbox(Some(root)) = &self.driver
            && paths
                .iter()
                .any(|p| root.starts_with(p) || p.starts_with(root))
        {
            return Err(io::Error::other(
                "keep the toolchain separate from task data",
            ));
        }
        Ok(())
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn with_timeout(mut self, limit: Duration) -> Self {
        self.timeout = limit;
        self
    }
    pub fn trusted(&self) -> bool {
        matches!(self.driver, Driver::Trusted)
    }
    pub fn silent(&self) -> Self {
        Self {
            driver: self.driver.clone(),
            path: self.path.clone(),
            tools: self.tools.clone(),
            helper_bin: self.helper_bin.clone(),
            _helpers: std::sync::Arc::clone(&self._helpers),
            id: self.id.clone(),
            timeout: self.timeout,
            on_output: None,
        }
    }
    pub(super) async fn attach(
        &self,
        start: Command,
        ws: &Workspace,
        label: &str,
        limit: Duration,
    ) -> io::Result<Outcome> {
        let folder = ws.outputs().join(label);
        fs::create_dir(&folder)?;
        let open = |name| {
            File::options()
                .read(true)
                .write(true)
                .create_new(true)
                .open(folder.join(name))
        };
        let mut stdout = (open("stdout")?, 0usize);
        let mut stderr = (open("stderr")?, 0usize);
        let result = run_piped(start.into(), None, limit, |kind, chunk| {
            let (file, count) = if kind == "stdout" {
                &mut stdout
            } else {
                &mut stderr
            };
            *count += chunk.len();
            if *count > MAX_OUTPUT {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            file.write_all(chunk)?;
            if let Some(emit) = self.on_output {
                emit(kind, chunk);
            }
            Ok(())
        })
        .await;
        let status = match result {
            Ok(exit) => format!(
                "exit {}",
                exit.code()
                    .ok_or_else(|| io::Error::other("lost process status"))?
            ),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => "timed out".into(),
            Err(e) if e.kind() == io::ErrorKind::FileTooLarge => "output limit".into(),
            Err(e) => return Err(e),
        };
        let number = label.rsplit('/').next().unwrap_or(label);
        let (stdout, stderr) = previews(&folder, number)?;
        Ok(Outcome {
            status,
            stdout,
            stderr,
        })
    }
}
fn window(path: &Path, kind: &str, number: &str) -> io::Result<Option<String>> {
    let size = path.metadata()?.len();
    if size == 0 {
        return Ok(None);
    }
    let mut file = File::open(path)?;
    let text = if size > WINDOW_BYTES {
        let edge = (WINDOW_BYTES / 2) as usize;
        let mut head = vec![0; edge];
        file.read_exact(&mut head)?;
        let mut tail = vec![0; edge];
        file.seek(SeekFrom::End(-(edge as i64)))?;
        file.read_exact(&mut tail)?;
        format!(
            "{}\n…[{} bytes omitted here; full output: $JEEVES_OUTPUTS/{number}/{kind}]…\n{}",
            String::from_utf8_lossy(&head),
            size - WINDOW_BYTES,
            String::from_utf8_lossy(&tail)
        )
    } else {
        let mut raw = Vec::with_capacity(size as usize);
        file.read_to_end(&mut raw)?;
        String::from_utf8_lossy(&raw).into_owned()
    };
    Ok(Some(text))
}
fn clip(text: &str, limit: usize, kind: &str, number: &str) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text.to_owned();
    }
    if limit == 0 {
        return String::new();
    }
    let head: String = text.chars().take(limit / 2).collect();
    let tail: String = {
        let mut rest: Vec<char> = text.chars().rev().take(limit - limit / 2).collect();
        rest.reverse();
        rest.into_iter().collect()
    };
    format!(
        "{head}\n…[{} chars truncated; full output: $JEEVES_OUTPUTS/{number}/{kind}]…\n{tail}",
        count - limit
    )
}
fn previews(folder: &Path, number: &str) -> io::Result<(String, String)> {
    let out = window(&folder.join("stdout"), "stdout", number)?;
    let err = window(&folder.join("stderr"), "stderr", number)?;
    let out_len = out.as_ref().map_or(0, |s| s.chars().count());
    let err_len = err.as_ref().map_or(0, |s| s.chars().count());
    let (out_limit, err_limit) = if out_len + err_len <= WINDOW_CHARS {
        (out_len, err_len)
    } else if err_len == 0 {
        (WINDOW_CHARS.min(out_len), 0)
    } else if out_len == 0 {
        (0, WINDOW_CHARS.min(err_len))
    } else {
        let floor = WINDOW_CHARS / 4;
        let out_base = out_len.min(floor);
        let err_base = err_len.min(floor);
        let remaining = WINDOW_CHARS - out_base - err_base;
        let out_demand = out_len - out_base;
        let err_demand = err_len - err_base;
        let total_demand = out_demand + err_demand;
        let out_extra = if total_demand == 0 {
            0
        } else {
            (remaining as u128 * out_demand as u128 / total_demand as u128) as usize
        };
        let err_extra = remaining - out_extra;
        (
            out_base + out_extra.min(out_demand),
            err_base + err_extra.min(err_demand),
        )
    };
    let render = |text: &Option<String>, kind: &str, limit: usize| match text {
        Some(text) if limit > 0 => format!("\n{kind}\n{}", clip(text, limit, kind, number)),
        _ => String::new(),
    };
    Ok((
        render(&out, "stdout", out_limit),
        render(&err, "stderr", err_limit),
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Execution, Workspace};
    #[tokio::test]
    async fn large_output_keeps_a_bounded_middle_truncated_preview() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let ws = Workspace::new(dir.path())?;
        let shell = Shell::open(Execution::Trusted)?;
        let run = ws.start_run()?;
        let label = format!("{run}/1");
        let folder = ws.outputs().join(&label);
        let mut command = Command::new("/bin/bash");
        command.args([
            "-c",
            "printf 'start'; head -c 60000 /dev/zero | tr '\\0' x; printf 'end'",
        ]);
        let outcome = shell
            .attach(command, &ws, &label, Duration::from_secs(5))
            .await?;
        assert_eq!(outcome.status, "exit 0");
        assert!(outcome.stdout.contains("start") && outcome.stdout.ends_with("end"));
        assert!(outcome.stdout.contains("chars truncated"));
        assert!(outcome.stdout.chars().count() < 25_000);
        let raw = fs::read_to_string(folder.join("stdout"))?;
        assert!(raw.starts_with("start") && raw.ends_with("end"));
        Ok(())
    }
    #[tokio::test]
    async fn stdout_and_stderr_share_one_character_budget() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let ws = Workspace::new(dir.path())?;
        let shell = Shell::open(Execution::Trusted)?;
        let run = ws.start_run()?;
        let label = format!("{run}/1");
        let mut command = Command::new("/bin/bash");
        command.args([
            "-c",
            "{ printf outstart; head -c 60000 /dev/zero | tr '\\0' o; printf outend; }; \
             { printf errstart; head -c 60000 /dev/zero | tr '\\0' e; printf errend; } >&2",
        ]);
        let outcome = shell
            .attach(command, &ws, &label, Duration::from_secs(5))
            .await?;
        assert_eq!(outcome.status, "exit 0");
        for text in [&outcome.stdout, &outcome.stderr] {
            assert!(text.contains("chars truncated"), "{text}");
        }
        assert!(outcome.stdout.contains("outstart") && outcome.stdout.contains("outend"));
        assert!(outcome.stderr.contains("errstart") && outcome.stderr.contains("errend"));
        assert!(outcome.stdout.chars().count() + outcome.stderr.chars().count() < 33_000);
        Ok(())
    }
}
