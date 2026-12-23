//! Only the login PATH is cached, in process memory. Never load or refresh
//! legacy shell-env.json. Isolated commands skip login and inherited variables.
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use tokio::process::Command;
use tokio::sync::OnceCell;

const INHERITED: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "TMP",
    "TEMP",
    "TERM",
    "COLORTERM",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "LC_MESSAGES",
    "TZ",
    "JEEVES_HOME",
    "VIRTUAL_ENV",
    "CONDA_PREFIX",
    "PYTHONPATH",
    "PYTHONDONTWRITEBYTECODE",
    "PYTHONNOUSERSITE",
    "PYTHONUTF8",
    "NODE_PATH",
    "GOPATH",
    "GOROOT",
    "JAVA_HOME",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "SDKROOT",
    "DEVELOPER_DIR",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CI",
    "NO_COLOR",
];

/// Native child processes start with the same small set of execution settings.
/// MCP may explicitly provide additional variables in its own configuration.
pub fn shell_environment() -> impl Iterator<Item = (&'static str, OsString)> {
    INHERITED
        .iter()
        .filter_map(|&key| std::env::var_os(key).map(|value| (key, value)))
}

static LOGIN_PATH: OnceCell<Option<OsString>> = OnceCell::const_new();

async fn login_path() -> Option<OsString> {
    use std::os::unix::ffi::OsStringExt;
    let mut login = Command::new("/bin/bash");
    login
        .env_clear()
        .envs(shell_environment())
        .current_dir(std::env::var_os("HOME")?)
        .args(["-lc", r#"printf '\0%s\0' "$PATH""#]);
    let mut stdout = Vec::new();
    let status = jeeves_digital::run_piped(
        login,
        None,
        std::time::Duration::from_secs(5),
        |stream, bytes| {
            if stream == "stdout" {
                if stdout.len() + bytes.len() > 65_536 {
                    return Err(std::io::Error::other("login output too large"));
                }
                stdout.extend_from_slice(bytes);
            }
            Ok(())
        },
    )
    .await
    .ok()?;
    if !status.success() {
        return None;
    }
    let path = stdout.split(|b| *b == 0).nth(1)?;
    if path.is_empty() {
        return None;
    }
    // Preserve the active virtual environment and explicit launcher PATH ahead
    // of any additional directories contributed by the login profile.
    let mut paths: Vec<_> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    for dir in std::env::split_paths(&OsString::from_vec(path.to_vec())) {
        if dir.is_absolute() && !paths.contains(&dir) {
            paths.push(dir);
        }
    }
    std::env::join_paths(paths).ok()
}

pub(crate) async fn command(cwd: &Path, script: &str) -> Command {
    let mut command = Command::new("/bin/bash");
    command.env_clear().envs(shell_environment());
    if let Some(path) = LOGIN_PATH.get_or_init(login_path).await {
        command.env("PATH", path);
    }
    command.arg("-c").arg(script).current_dir(cwd);
    command
}

pub(crate) fn container_runtime() -> Option<PathBuf> {
    let executable = |path: &Path| {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if let Some(explicit) = std::env::var_os("JEEVES_CONTAINER_RUNTIME") {
        let path = PathBuf::from(explicit);
        if executable(&path) {
            return Some(path);
        }
        if !path
            .components()
            .any(|c| c != std::path::Component::Normal(c.as_os_str()))
        {
            for dir in std::env::split_paths(&std::env::var_os("PATH")?) {
                let candidate = dir.join(&path);
                if executable(&candidate) {
                    return Some(candidate);
                }
            }
        }
        return None;
    }
    for name in ["docker", "podman"] {
        for dir in std::env::split_paths(&std::env::var_os("PATH")?) {
            let candidate = dir.join(name);
            if executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

pub(crate) fn container_image() -> Option<String> {
    std::env::var("JEEVES_CONTAINER_IMAGE")
        .ok()
        .map(|image| image.trim().to_owned())
        .filter(|image| !image.is_empty())
}

fn container_run_args(
    cwd: &Path,
    logs: &Path,
    image: &str,
    script: &str,
    turn_status: Option<&str>,
) -> Vec<OsString> {
    let uid = nix::unistd::getuid().as_raw();
    let gid = nix::unistd::getgid().as_raw();
    let mut args: Vec<OsString> = [
        "run",
        "--rm",
        "--init",
        "--network",
        "none",
        "--cap-drop",
        "ALL",
        "--security-opt",
        "no-new-privileges",
        "--read-only",
        "--tmpfs",
        "/tmp:rw,mode=1777,nosuid,size=256m",
        "--tmpfs",
        "/home/sandbox:rw,mode=1777,nosuid,size=64m",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    args.push("--user".into());
    args.push(format!("{uid}:{gid}").into());
    args.push("--volume".into());
    args.push(format!("{}:/workspace:rw", cwd.display()).into());
    args.push("--volume".into());
    args.push(format!("{}:/logs:ro", logs.display()).into());
    args.push("--workdir".into());
    args.push("/workspace".into());
    for (key, value) in [
        ("HOME", "/home/sandbox"),
        ("TMPDIR", "/tmp"),
        ("LANG", "en_US.UTF-8"),
        ("JEEVES_OUTPUTS", "/logs"),
    ] {
        args.push("--env".into());
        args.push(format!("{key}={value}").into());
    }
    if let Some(status) = turn_status {
        args.push("--env".into());
        args.push(format!("JEEVES_TURN_STATUS={status}").into());
    }
    args.push("--entrypoint".into());
    args.push("/bin/bash".into());
    args.push(image.into());
    for value in ["--noprofile", "--norc", "-c", script] {
        args.push(value.into());
    }
    args
}

/// Explicit container execution. The caller opts in per session and must set
/// `JEEVES_CONTAINER_IMAGE`; a missing runtime or image blocks instead of
/// falling back to the native shell.
pub(crate) async fn container_command(
    cwd: &Path,
    script: &str,
    logs: &Path,
    turn_status: Option<&str>,
) -> std::io::Result<Command> {
    let runtime = container_runtime().ok_or_else(|| {
        std::io::Error::other("Container runtime is unavailable; refusing native fallback.")
    })?;
    let image = container_image().ok_or_else(|| {
        std::io::Error::other("JEEVES_CONTAINER_IMAGE is required for a container session.")
    })?;
    std::fs::create_dir_all(logs)?;
    let cwd = cwd.canonicalize()?;
    let logs = logs.canonicalize()?;
    let cwd_text = cwd.to_string_lossy();
    if cwd_text.contains([':', ',', '\n']) {
        return Err(std::io::Error::other(
            "Container workspace path contains unsupported characters.",
        ));
    }
    let mut child = Command::new(runtime);
    child
        .env_clear()
        .envs(
            [
                "PATH",
                "HOME",
                "TMPDIR",
                "TMP",
                "TEMP",
                "USER",
                "DOCKER_HOST",
                "DOCKER_CONFIG",
                "DOCKER_CONTEXT",
                "XDG_RUNTIME_DIR",
                "CONTAINER_HOST",
            ]
            .iter()
            .filter_map(|key| std::env::var_os(key).map(|value| (*key, value))),
        )
        .args(container_run_args(&cwd, &logs, &image, script, turn_status))
        .current_dir(&cwd);
    Ok(child)
}

impl crate::GeneralHost {
    pub fn isolation_available() -> bool {
        cfg!(target_os = "macos") && Path::new("/usr/bin/sandbox-exec").is_file()
    }

    pub fn container_available() -> bool {
        container_runtime().is_some() && container_image().is_some()
    }

    pub(crate) fn validate_shell(&self, mode: crate::ShellMode, cwd: &Path) -> Result<(), String> {
        if mode == crate::ShellMode::Native {
            return Ok(());
        }
        match mode {
            crate::ShellMode::Isolated if !Self::isolation_available() => {
                return Err("Isolated shell is unavailable on this host.".into());
            }
            crate::ShellMode::Container if !Self::container_available() => {
                return Err(
                    "Container isolation requires docker or podman and JEEVES_CONTAINER_IMAGE; refusing native fallback."
                        .into(),
                );
            }
            _ => {}
        }
        let home = self.home().canonicalize().map_err(|e| e.to_string())?;
        let private = home.join("general/workspaces");
        let user = std::env::var_os("HOME").and_then(|p| Path::new(&p).canonicalize().ok());
        if !cwd.canonicalize().is_ok_and(|p| p == cwd)
            || cwd.parent().is_none()
            || user.is_some_and(|u| u.starts_with(cwd))
            || home.starts_with(cwd)
            || (cwd.starts_with(&home) && cwd.parent() != Some(&private))
        {
            return Err(
                "Select a dedicated workspace outside the home and session data folders.".into(),
            );
        }
        if mode == crate::ShellMode::Container && cwd.to_string_lossy().contains([':', ',', '\n']) {
            return Err("Container workspace path contains unsupported characters.".into());
        }
        Ok(())
    }

    pub(crate) fn session_hooks(&self, mode: crate::ShellMode) -> crate::workbench::hooks::Hooks {
        match mode {
            crate::ShellMode::Native => crate::workbench::hooks::load(self.general_dir()),
            crate::ShellMode::Isolated | crate::ShellMode::Container => Default::default(),
        }
    }
}

/// Keep the private HOME alive only for this invocation. A missing launcher,
/// altered path or rejected profile cannot select the native shell.
pub(crate) async fn session_command(
    cwd: &Path,
    script: &str,
    restricted_logs: Option<&Path>,
) -> std::io::Result<(Command, Option<tempfile::TempDir>)> {
    let Some(logs) = restricted_logs else {
        let mut child = command(cwd, script).await;
        if let Ok(executable) = std::env::current_exe() {
            child.env("JEEVES_EXECUTABLE", executable);
        }
        return Ok((child, None));
    };
    std::fs::create_dir_all(logs)?;
    if !crate::GeneralHost::isolation_available()
        || cwd.canonicalize()? != cwd
        || logs.is_symlink()
        || logs.canonicalize()?.starts_with(cwd)
    {
        return Err(std::io::Error::other(
            "Isolated shell cannot use this workspace or output path.",
        ));
    }
    let logs = logs.canonicalize()?;
    let temp = tempfile::tempdir_in(logs.parent().ok_or(std::io::ErrorKind::InvalidInput)?)?;
    let mut child = Command::new("/usr/bin/sandbox-exec");
    child
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("HOME", temp.path())
        .env("TMPDIR", temp.path())
        .env("LANG", "en_US.UTF-8")
        .env("JEEVES_OUTPUTS", &logs)
        .current_dir(cwd);
    for (key, value) in [
        ("WORK", cwd),
        ("GIT", &cwd.join(".git")),
        ("LOGS", logs.as_path()),
        ("TEMP", temp.path()),
    ] {
        let mut arg = OsString::from(format!("{key}="));
        arg.push(value);
        child.arg("-D").arg(arg);
    }
    child.args([
        "-p",
        include_str!("shell.sb"),
        "/bin/bash",
        "--noprofile",
        "--norc",
        "-c",
        script,
    ]);
    Ok((child, Some(temp)))
}

/// Hooks and explicit user commands keep only a bounded tail.
pub(crate) async fn tail(
    command: Command,
    input: Option<&[u8]>,
    seconds: u64,
) -> Result<(Option<i64>, String), String> {
    const LIMIT: usize = 160_004;
    let mut tail = std::collections::VecDeque::new();
    let mut omitted = false;
    let status = jeeves_digital::run_piped(
        command,
        input,
        std::time::Duration::from_secs(seconds),
        |_, bytes| {
            let extra = (tail.len() + bytes.len()).saturating_sub(LIMIT);
            omitted |= extra > 0;
            tail.drain(..extra);
            tail.extend(bytes.iter().copied());
            Ok(())
        },
    )
    .await
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::TimedOut {
            format!("command timed out after {seconds}s")
        } else {
            e.to_string()
        }
    })?;
    let text = String::from_utf8_lossy(tail.make_contiguous());
    let skip = text.chars().count().saturating_sub(40_000);
    let text = if omitted || skip > 0 {
        format!(
            "… earlier output truncated …\n{}",
            text.chars().skip(skip).collect::<String>()
        )
    } else {
        text.into_owned()
    };
    Ok((status.code().map(i64::from), text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn native_shell_credentials_are_not_inherited_or_cached() {
        // The parent test sets only synthetic values in a new process; never
        // mutate shared environment variables in a parallel test runner.
        let dir = tempfile::tempdir().unwrap();
        if std::env::var_os("JEEVES_SECRET_FIXTURE").is_none() {
            let home = dir.path().join(".jeeves");
            let general = home.join("general");
            std::fs::create_dir_all(&general).unwrap();
            let cache = general.join("shell-env.json");
            let legacy = br#"{"version":1,"fingerprint":"old","env":[["OLD_KEY","synthetic"]]}"#;
            std::fs::write(&cache, legacy).unwrap();
            std::fs::write(
                dir.path().join(".bash_profile"),
                "export PROFILE_KEY=synthetic\n",
            )
            .unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "workbench::shell::tests::native_shell_credentials_are_not_inherited_or_cached",
                ])
                .env("HOME", dir.path())
                .env("JEEVES_HOME", &home)
                .env("JEEVES_SECRET_FIXTURE", "1")
                .env("OPENAI_API_KEY", "synthetic")
                .env("DEEPSEEK_API_KEY", "synthetic")
                .env("CUSTOM_PROVIDER_VARIABLE", "synthetic")
                .output()
                .unwrap();
            assert!(result.status.success());
            assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            assert_eq!(std::fs::read(cache).unwrap(), legacy);
            return;
        }
        for _ in 0..2 {
            let result = command(dir.path(), r#"test -n "$PATH" && test -z "${OPENAI_API_KEY}${DEEPSEEK_API_KEY}${CUSTOM_PROVIDER_VARIABLE}${JEEVES_SECRET_FIXTURE}${OLD_KEY}${PROFILE_KEY}""#)
                .await.status().await.unwrap();
            assert!(result.success());
        }
        assert!(!dir.path().join("shell-env.json").exists());
    }
}

#[cfg(test)]
mod container_tests {
    use super::*;

    #[test]
    fn container_args_isolate_network_filesystem_and_credentials() {
        let args = container_run_args(
            Path::new("/tmp/work"),
            Path::new("/tmp/logs"),
            "debian:bookworm-slim",
            "echo hi",
            Some("{\"elapsed_ms\":1}"),
        );
        let args: Vec<String> = args
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let joined = args.join(" ");
        assert!(joined.contains("--network none"));
        assert!(joined.contains("--cap-drop ALL"));
        assert!(joined.contains("--read-only"));
        assert!(joined.contains("/tmp/work:/workspace:rw"));
        assert!(joined.contains("/tmp/logs:/logs:ro"));
        assert!(joined.contains("--workdir /workspace"));
        assert!(joined.contains("JEEVES_OUTPUTS=/logs"));
        assert!(joined.contains("JEEVES_TURN_STATUS="));
        assert!(!joined.contains("OPENAI_API_KEY"));
        assert!(!joined.contains("JEEVES_HOME="));
        assert_eq!(args.last().map(String::as_str), Some("echo hi"));
        assert!(args.iter().any(|arg| arg.contains(":/workspace:rw")));
    }

    #[tokio::test]
    async fn container_mode_fails_closed_and_rejects_home_workspace() {
        let temp = tempfile::tempdir().unwrap();
        let host = crate::GeneralHost::open(temp.path()).unwrap();
        let work = temp.path().join("work");
        std::fs::create_dir(&work).unwrap();
        assert!(
            host.validate_shell(crate::ShellMode::Container, temp.path())
                .is_err()
        );
        if !crate::GeneralHost::container_available() {
            let error = host
                .validate_shell(crate::ShellMode::Container, &work)
                .unwrap_err();
            assert!(error.contains("Container isolation requires"), "{error}");
            assert!(
                host.create_session_with_shell(&work, None, crate::ShellMode::Container)
                    .await
                    .is_err()
            );
        }
    }
}
