//! Child process groups, piped input and bounded execution time.
use rustix::process::{Pid, Signal, kill_process_group};
use std::{io, process::Stdio, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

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
        // This future is also nested in login PATH discovery and every
        // session operation. Allocate the pipe buffers only when polled.
        let mut buffers = vec![0u8; 16 * 1024];
        let (out, err) = buffers.split_at_mut(8192);
        let (mut have_out, mut have_err) = (true, true);
        while have_out || have_err {
            tokio::select! {
                result = stdout.read(out), if have_out => {
                    let n = result?;
                    have_out = n!=0;
                    if have_out {emit("stdout",&out[..n])?;}
                }
                result = stderr.read(err), if have_err => {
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
            // Give tools a brief chance to flush logs and remove temporary files
            // before the group is forcibly killed. Never reuse this PID after
            // the child has been reaped.
            let _ = kill_process_group(pid, Signal::TERM);
            let exited = tokio::time::timeout(Duration::from_millis(500), child.wait()).await;
            if !matches!(exited, Ok(Ok(_))) {
                let _ = kill_process_group(pid, Signal::KILL);
                let _ = child.wait().await;
            }
            group.disarm();
            Err(match failure {
                Ok(Err(e)) => e,
                _ => io::ErrorKind::TimedOut.into(),
            })
        }
    }
}
