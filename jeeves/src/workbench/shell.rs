//! Only the login PATH is cached, in process memory. Never load or refresh
//! legacy shell-env.json. Isolated commands skip login and inherited variables.
use std::ffi::OsString;
use std::path::Path;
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

impl crate::GeneralHost {
    pub fn isolation_available() -> bool {
        cfg!(target_os = "macos") && Path::new("/usr/bin/sandbox-exec").is_file()
    }

    pub(crate) fn validate_shell(&self, mode: crate::ShellMode, cwd: &Path) -> Result<(), String> {
        if mode == crate::ShellMode::Native {
            return Ok(());
        }
        if !Self::isolation_available() {
            return Err("Isolated shell is unavailable on this host.".into());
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
        Ok(())
    }

    pub(crate) fn session_hooks(&self, mode: crate::ShellMode) -> crate::workbench::hooks::Hooks {
        match mode {
            crate::ShellMode::Native => crate::workbench::hooks::load(self.general_dir()),
            crate::ShellMode::Isolated => Default::default(),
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
