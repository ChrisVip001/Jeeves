//! Managed background shell jobs. The host records ownership, a process start
//! time fingerprint and an output log; the model inspects them through the
//! existing `bash` tool using the `jeeves job ...` CLI. A completed process is
//! never treated as an independent verification of its effects.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT_JOB: AtomicU64 = AtomicU64::new(0);
const LOG_TAIL_BYTES: u64 = 64 * 1024;
const MAX_WAIT: Duration = Duration::from_secs(3600);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JobMeta {
    pub id: String,
    pub command: String,
    pub pid: u32,
    pub start_time: String,
    pub created_at: u64,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

fn jobs_dir_from(outputs: &Path) -> PathBuf {
    outputs
        .parent()
        .map_or_else(|| outputs.join("jobs"), |parent| parent.join("jobs"))
}

fn meta_path(jobs: &Path, id: &str) -> PathBuf {
    jobs.join(id).join("meta.json")
}

fn exit_path(jobs: &Path, id: &str) -> PathBuf {
    jobs.join(id).join("exit_code")
}

fn stopped_path(jobs: &Path, id: &str) -> PathBuf {
    jobs.join(id).join("stopped.json")
}

fn log_path(jobs: &Path, id: &str) -> PathBuf {
    jobs.join(id).join("output.log")
}

fn heartbeat_path(jobs: &Path, id: &str) -> PathBuf {
    jobs.join(id).join("heartbeat")
}

fn read_meta(jobs: &Path, id: &str) -> Result<JobMeta, String> {
    if !valid_id(id) {
        return Err("invalid job id".to_owned());
    }
    let bytes =
        fs::read(meta_path(jobs, id)).map_err(|error| format!("no such job {id}: {error}"))?;
    serde_json::from_slice(&bytes).map_err(|error| format!("job metadata is unreadable: {error}"))
}

fn process_start_time(pid: u32) -> Option<String> {
    let output = std::process::Command::new("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .env_clear()
        .env("PATH", "/bin:/usr/bin")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn pid_exists(pid: u32) -> bool {
    i32::try_from(pid)
        .ok()
        .map(nix::unistd::Pid::from_raw)
        .is_some_and(|pid| nix::sys::signal::kill(pid, None).is_ok())
}

/// Running only when the recorded process identity still matches. On hosts
/// where process start time is unavailable, the job's heartbeat child proves
/// liveness. A reused PID has no fresh heartbeat and is never signalled.
fn process_state(jobs: &Path, meta: &JobMeta) -> &'static str {
    if !pid_exists(meta.pid) {
        return "exited";
    }
    if let Some(current) = process_start_time(meta.pid)
        && !meta.start_time.is_empty()
    {
        return if current == meta.start_time {
            "running"
        } else {
            "orphaned"
        };
    }
    let heartbeat_fresh = fs::metadata(heartbeat_path(jobs, &meta.id))
        .ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(5));
    if heartbeat_fresh {
        "running"
    } else {
        "orphaned"
    }
}

fn job_status(jobs: &Path, meta: &JobMeta) -> Value {
    let id = &meta.id;
    if let Ok(text) = fs::read_to_string(exit_path(jobs, id))
        && let Ok(code) = text.trim().parse::<i64>()
    {
        return json!({
            "id": id, "state": "exited", "exit_code": code,
            "pid": meta.pid, "created_at": meta.created_at,
            "log": log_path(jobs, id).to_string_lossy(),
        });
    }
    if let Ok(text) = fs::read_to_string(stopped_path(jobs, id))
        && let Ok(value) = serde_json::from_str::<Value>(&text)
        && value["confirmed"] == true
    {
        return json!({
            "id": id, "state": "stopped", "exit_code": null,
            "pid": meta.pid, "created_at": meta.created_at,
            "stop": value,
            "log": log_path(jobs, id).to_string_lossy(),
        });
    }
    let process = process_state(jobs, meta);
    let state = match process {
        "running" => "running",
        "orphaned" => "orphaned",
        _ => "exited_without_code",
    };
    json!({
        "id": id, "state": state, "exit_code": null,
        "pid": meta.pid, "created_at": meta.created_at,
        "log": log_path(jobs, id).to_string_lossy(),
    })
}

fn tail_text(path: &Path, max_bytes: u64) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|error| error.to_string())?;
    let len = file.metadata().map_err(|error| error.to_string())?.len();
    let start = len.saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start))
        .map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    let text = String::from_utf8_lossy(&bytes);
    if start > 0 {
        Ok(text.trim_start_matches('\u{FFFD}').to_owned())
    } else {
        Ok(text.into_owned())
    }
}

async fn write_meta(path: &Path, meta: &JobMeta) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "job directory is missing".to_owned())?;
    let bytes = serde_json::to_vec_pretty(meta).map_err(|error| error.to_string())?;
    let path = path.to_owned();
    let parent = parent.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut temp =
            tempfile::NamedTempFile::new_in(&parent).map_err(|error| error.to_string())?;
        std::io::Write::write_all(&mut temp, &bytes).map_err(|error| error.to_string())?;
        temp.as_file()
            .sync_all()
            .map_err(|error| error.to_string())?;
        temp.persist(&path)
            .map_err(|error| error.error.to_string())?;
        Ok::<_, String>(())
    })
    .await
    .map_err(|error| error.to_string())?
}

const WRAPPER: &str = r#"
( while :; do : > "$JEEVES_JOB_HEARTBEAT"; sleep 1; done ) &
heartbeat=$!
/bin/bash -c "$JEEVES_JOB_COMMAND" > "$JEEVES_JOB_LOG" 2>&1
code=$?
kill "$heartbeat" 2>/dev/null
wait "$heartbeat" 2>/dev/null
rm -f "$JEEVES_JOB_HEARTBEAT"
tmp="$JEEVES_JOB_EXIT.tmp"
printf '%s\n' "$code" > "$tmp" && mv "$tmp" "$JEEVES_JOB_EXIT"
exit "$code"
"#;

pub async fn spawn(outputs: &Path, cwd: &Path, command: &str) -> Result<Value, String> {
    let jobs = jobs_dir_from(outputs);
    let id = format!(
        "job-{}-{}",
        super::now_ms(),
        NEXT_JOB.fetch_add(1, Ordering::Relaxed) + 1
    );
    let dir = jobs.join(&id);
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let log = log_path(&jobs, &id);
    let exit = exit_path(&jobs, &id);
    let heartbeat = heartbeat_path(&jobs, &id);
    fs::write(&heartbeat, b"started").map_err(|error| error.to_string())?;
    let log_file = fs::File::create(&log).map_err(|error| error.to_string())?;
    let err_file = log_file.try_clone().map_err(|error| error.to_string())?;
    let mut process = super::shell::command(cwd, WRAPPER).await;
    process
        .env("JEEVES_JOB_COMMAND", command)
        .env("JEEVES_JOB_LOG", &log)
        .env("JEEVES_JOB_EXIT", &exit)
        .env("JEEVES_JOB_HEARTBEAT", &heartbeat)
        .env("JEEVES_JOBS", &jobs)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(err_file))
        .process_group(0)
        .kill_on_drop(false);
    let child = process
        .spawn()
        .map_err(|error| format!("could not start background job: {error}"))?;
    let pid = child
        .id()
        .ok_or_else(|| "background job has no pid".to_owned())?;
    let start_time = process_start_time(pid).unwrap_or_default();
    let meta = JobMeta {
        id: id.clone(),
        command: command.to_owned(),
        pid,
        start_time,
        created_at: super::now_ms(),
    };
    write_meta(&meta_path(&jobs, &id), &meta).await?;
    Ok(json!({
        "id": id,
        "pid": pid,
        "state": "running",
        "note": "Background job started. This receipt is not task completion; inspect or wait with the job command before claiming results.",
        "log": log.to_string_lossy(),
    }))
}

fn resolve_jobs(jobs_env: Option<&str>) -> Result<PathBuf, String> {
    let raw = jobs_env
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            "JEEVES_JOBS is not set; run job commands inside a Jeeves shell.".to_owned()
        })?;
    Ok(PathBuf::from(raw))
}

pub async fn list_from(outputs: &Path) -> Result<Value, String> {
    let jobs = jobs_dir_from(outputs);
    let mut entries = Vec::new();
    if let Ok(read) = fs::read_dir(&jobs) {
        for entry in read.flatten() {
            if !entry.path().is_dir() {
                continue;
            }
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if let Ok(meta) = read_meta(&jobs, &id) {
                entries.push((meta.created_at, meta.id.clone(), job_status(&jobs, &meta)));
            }
        }
    }
    entries.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    Ok(json!({
        "jobs": entries.into_iter().map(|(_, _, status)| status).collect::<Vec<_>>()
    }))
}

pub fn status_from(outputs: &Path, id: &str) -> Result<Value, String> {
    let jobs = jobs_dir_from(outputs);
    let meta = read_meta(&jobs, id)?;
    Ok(job_status(&jobs, &meta))
}

pub async fn wait_from(outputs: &Path, id: &str, seconds: u64) -> Result<Value, String> {
    let jobs = jobs_dir_from(outputs);
    let meta = read_meta(&jobs, id)?;
    let deadline = Instant::now() + Duration::from_secs(seconds.min(MAX_WAIT.as_secs()));
    loop {
        let status = job_status(&jobs, &meta);
        let state = status["state"].as_str().unwrap_or("");
        if state != "running" {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            return Ok(json!({
                "id": id, "state": "running", "timed_out": true,
                "pid": meta.pid, "log": log_path(&jobs, id).to_string_lossy(),
            }));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub async fn logs_from(outputs: &Path, id: &str, tail_bytes: u64) -> Result<String, String> {
    let jobs = jobs_dir_from(outputs);
    let meta = read_meta(&jobs, id)?;
    tail_text(&log_path(&jobs, &meta.id), tail_bytes.min(LOG_TAIL_BYTES))
}

pub async fn kill_from(outputs: &Path, id: &str) -> Result<Value, String> {
    let jobs = jobs_dir_from(outputs);
    let meta = read_meta(&jobs, id)?;
    let current = job_status(&jobs, &meta);
    if current["state"] == "exited" || current["state"] == "stopped" {
        return Ok(current);
    }
    if process_state(&jobs, &meta) != "running" {
        return Ok(current);
    }
    let pid = i32::try_from(meta.pid)
        .map(nix::unistd::Pid::from_raw)
        .map_err(|_| "invalid job pid".to_owned())?;
    let _ = nix::sys::signal::killpg(pid, nix::sys::signal::Signal::SIGTERM);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if process_state(&jobs, &meta) != "running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mut confirmed = process_state(&jobs, &meta) != "running";
    if !confirmed {
        let _ = nix::sys::signal::killpg(pid, nix::sys::signal::Signal::SIGKILL);
        tokio::time::sleep(Duration::from_millis(200)).await;
        confirmed = process_state(&jobs, &meta) != "running";
    }
    let stop = json!({
        "confirmed": confirmed,
        "signal": if confirmed { "terminated" } else { "kill_unconfirmed" },
        "at": super::now_ms(),
    });
    if confirmed {
        let path = stopped_path(&jobs, id);
        if let Some(parent) = path.parent() {
            let _ = fs::write(parent.join("stopped.json.tmp"), stop.to_string());
            let _ = fs::rename(parent.join("stopped.json.tmp"), &path);
        }
    }
    Ok(json!({
        "id": id, "state": if confirmed { "stopped" } else { "running" },
        "confirmed": confirmed, "signal": stop["signal"],
    }))
}

/// CLI entry used through the single `bash` tool: `jeeves job ...`.
pub async fn cli(args: &[String]) -> Result<i32, String> {
    let jobs = resolve_jobs(std::env::var("JEEVES_JOBS").ok().as_deref())?;
    match args {
        [action] if action == "list" => {
            println!("{}", list_from(&jobs).await?);
        }
        [action, id] if action == "status" => {
            println!("{}", status_from(&jobs, id)?);
        }
        [action, id, rest @ ..] if action == "logs" => {
            let tail = match rest {
                [] => 200u64.min(LOG_TAIL_BYTES),
                [flag, n] if flag == "--tail" => n
                    .parse::<u64>()
                    .map_err(|_| "usage: jeeves job logs ID [--tail BYTES]".to_owned())?
                    .min(LOG_TAIL_BYTES),
                _ => return Err("usage: jeeves job logs ID [--tail BYTES]".to_owned()),
            };
            print!("{}", logs_from(&jobs, id, tail).await?);
        }
        [action, id, rest @ ..] if action == "wait" => {
            let seconds = match rest {
                [] => 120u64,
                [flag, n] if flag == "--timeout_s" => n
                    .parse::<u64>()
                    .map_err(|_| "usage: jeeves job wait ID [--timeout_s SECONDS]".to_owned())?
                    .min(MAX_WAIT.as_secs()),
                _ => return Err("usage: jeeves job wait ID [--timeout_s SECONDS]".to_owned()),
            };
            println!("{}", wait_from(&jobs, id, seconds).await?);
        }
        [action, id] if action == "kill" => {
            println!("{}", kill_from(&jobs, id).await?);
        }
        _ => return Err("usage: jeeves job list|status ID|logs ID [--tail BYTES]|wait ID [--timeout_s SECONDS]|kill ID".to_owned()),
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outputs(dir: &Path) -> PathBuf {
        dir.join("session").join("outputs")
    }

    #[tokio::test]
    async fn background_job_records_log_and_exit_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let outputs = outputs(dir.path());
        fs::create_dir_all(&outputs).unwrap();
        let cwd = dir.path();
        let started = spawn(&outputs, cwd, "printf 'hello-job' ; sleep 0.1")
            .await
            .unwrap();
        let id = started["id"].as_str().unwrap().to_owned();
        let waited = wait_from(&outputs, &id, 5).await.unwrap();
        assert_eq!(waited["state"], "exited", "{waited}");
        assert_eq!(waited["exit_code"], 0);
        assert_eq!(
            logs_from(&outputs, &id, LOG_TAIL_BYTES).await.unwrap(),
            "hello-job"
        );
        let listed = list_from(&outputs).await.unwrap();
        assert_eq!(listed["jobs"][0]["id"], id.as_str());
    }

    #[tokio::test]
    async fn background_job_can_be_killed_and_reports_confirmed_stop() {
        let dir = tempfile::tempdir().unwrap();
        let outputs = outputs(dir.path());
        fs::create_dir_all(&outputs).unwrap();
        let started = spawn(&outputs, dir.path(), "sleep 10").await.unwrap();
        let id = started["id"].as_str().unwrap().to_owned();
        let running = wait_from(&outputs, &id, 0).await.unwrap();
        assert_eq!(running["state"], "running", "{running}");
        let stopped = kill_from(&outputs, &id).await.unwrap();
        assert_eq!(stopped["state"], "stopped", "{stopped}");
        assert_eq!(stopped["confirmed"], true);
        let later = status_from(&outputs, &id).unwrap();
        assert_eq!(later["state"], "stopped");
    }

    #[tokio::test]
    async fn reused_pid_fingerprint_is_never_signalled() {
        let dir = tempfile::tempdir().unwrap();
        let outputs = outputs(dir.path());
        fs::create_dir_all(&outputs).unwrap();
        let started = spawn(&outputs, dir.path(), "sleep 0.5").await.unwrap();
        let id = started["id"].as_str().unwrap().to_owned();
        let jobs = jobs_dir_from(&outputs);
        let mut meta = read_meta(&jobs, &id).unwrap();
        meta.start_time = "definitely-not-this-process".to_owned();
        fs::write(meta_path(&jobs, &id), serde_json::to_vec(&meta).unwrap()).unwrap();
        // Without process start-time inspection, a missing heartbeat is the
        // equivalent proof that a reused PID is no longer owned by this job.
        let _ = fs::remove_file(heartbeat_path(&jobs, &id));
        let status = status_from(&outputs, &id).unwrap();
        assert_eq!(status["state"], "orphaned", "{status}");
        let killed = kill_from(&outputs, &id).await.unwrap();
        assert_eq!(killed["state"], "orphaned", "{killed}");
        // Let the harmless helper process exit on its own.
        tokio::time::sleep(Duration::from_millis(650)).await;
    }

    #[tokio::test]
    async fn unconfirmed_stop_receipt_is_not_reported_as_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let outputs = outputs(dir.path());
        fs::create_dir_all(&outputs).unwrap();
        let started = spawn(&outputs, dir.path(), "sleep 10").await.unwrap();
        let id = started["id"].as_str().unwrap().to_owned();
        let jobs = jobs_dir_from(&outputs);
        fs::write(
            stopped_path(&jobs, &id),
            json!({"confirmed": false, "signal": "kill_unconfirmed", "at": 1}).to_string(),
        )
        .unwrap();
        assert_eq!(status_from(&outputs, &id).unwrap()["state"], "running");
        let stopped = kill_from(&outputs, &id).await.unwrap();
        assert_eq!(stopped["state"], "stopped");
        assert_eq!(stopped["confirmed"], true);
    }

    #[tokio::test]
    async fn background_job_refreshes_heartbeat_while_running() {
        let dir = tempfile::tempdir().unwrap();
        let outputs = outputs(dir.path());
        fs::create_dir_all(&outputs).unwrap();
        let started = spawn(&outputs, dir.path(), "sleep 2").await.unwrap();
        let id = started["id"].as_str().unwrap().to_owned();
        let jobs = jobs_dir_from(&outputs);
        let heartbeat = heartbeat_path(&jobs, &id);
        let deadline = Instant::now() + Duration::from_secs(3);
        while fs::metadata(&heartbeat).map(|m| m.len()).unwrap_or(1) != 0 {
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let _ = kill_from(&outputs, &id).await.unwrap();
    }
}
