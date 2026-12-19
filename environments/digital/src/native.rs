//! Launch foreground commands with a fresh home and a closed environment.
//! Only an explicit Trusted request may run without an OS profile.
use super::{
    Shell, Workspace, helpers,
    shell::{Driver, Outcome},
};
use std::{
    io,
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

const SANDBOX: &str = "/usr/bin/sandbox-exec";
const PROFILE: &str = include_str!("sandbox.sb");

fn sandbox(
    work: &Path,
    logs: &Path,
    temp: &Path,
    tools: Option<&Path>,
    helpers: Option<&Path>,
    git: Option<&Path>,
    writable: &Path,
) -> Command {
    let mut cmd = Command::new(SANDBOX);
    cmd.env_clear();
    if let Some(repo) = git {
        cmd.env("GIT_DIR", repo)
            .env("GIT_WORK_TREE", work)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_ATTR_NOSYSTEM", "1");
    }
    // Profile parameters keep host paths out of executable policy text.
    for (key, value) in [
        ("WORK", work),
        ("WRITE", writable),
        ("LOGS", logs),
        ("TEMP", temp),
        ("TOOLS", tools.unwrap_or(temp)),
        ("HELPERS", helpers.unwrap_or(temp)),
        ("REPO", git.unwrap_or(temp)),
    ] {
        let mut param = std::ffi::OsString::from(key);
        param.push("=");
        param.push(value);
        cmd.arg("-D").arg(param);
    }
    cmd.args(["-p", PROFILE, "/bin/bash"]);
    cmd
}

// A disposable, one-commit Git view of imported bytes. Run even initialization
// in Seatbelt with a read-only tree and system binaries, never a source hook.
pub(super) fn repository(work: &Path) -> io::Result<Option<tempfile::TempDir>> {
    let repo = tempfile::tempdir()?;
    let dir = repo.path().canonicalize()?;
    let status = sandbox(work, &dir, &dir, None, None, None, &dir)
        .current_dir(work)
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &dir)
        .env("TMPDIR", &dir)
        .env("GIT_DIR", &dir)
        .env("GIT_WORK_TREE", work)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .args([
            "-ec",
            r#"
git --version 2>/dev/null || exit 69
git init -q --template=
git config core.hooksPath /dev/null
mkdir -p "$GIT_DIR/info"
printf '%s\n' '* -text -ident -filter -crlf !eol !working-tree-encoding' >"$GIT_DIR/info/attributes"
git add -f --all
tree=$(git write-tree)
export GIT_AUTHOR_NAME=Snapshot GIT_COMMITTER_NAME=Snapshot
export GIT_AUTHOR_EMAIL=snapshot@invalid GIT_COMMITTER_EMAIL=snapshot@invalid
export GIT_AUTHOR_DATE=2000-01-01T00:00:00Z GIT_COMMITTER_DATE=2000-01-01T00:00:00Z
head=$(git commit-tree "$tree" -m 'Imported workspace')
git update-ref HEAD "$head"
"#,
        ])
        .status()?;
    match status.code() {
        Some(0) => Ok(Some(repo)),
        Some(69) => Ok(None), // System Git is optional.
        _ => Err(io::Error::other("cannot create sandbox Git snapshot")),
    }
}

pub(super) fn open(trusted: bool, tools: Option<&Path>) -> io::Result<Shell> {
    let (driver, id) = if trusted {
        (Driver::Trusted, "trusted-host:/bin/bash".to_owned())
    } else {
        if !cfg!(target_os = "macos") || !Path::new(SANDBOX).is_file() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "macOS sandbox-exec is unavailable. An isolated local run requires macOS Seatbelt.",
            ));
        }
        if rustix::process::getuid().is_root() {
            return Err(io::Error::other(
                "native sandbox requires a non-root account",
            ));
        }
        let tools = tools
            .map(|root| {
                let root = root.canonicalize()?;
                let home = std::env::var_os("HOME").and_then(|p| Path::new(&p).canonicalize().ok());
                if root.parent().is_none()
                    || home.is_some_and(|h| h.starts_with(&root))
                    || std::env::temp_dir().canonicalize()?.starts_with(&root)
                    || !root.join("bin").is_dir()
                    || root.to_str().is_none_or(|s| s.contains([':', '\n', '\r']))
                {
                    return Err(io::Error::other(
                        "select a dedicated toolchain directory containing bin",
                    ));
                }
                Ok(root)
            })
            .transpose()?;
        use sha2::{Digest, Sha256};
        let id = format!("macos-sandbox:{:x}:{tools:?}", Sha256::digest(PROFILE));
        (Driver::Sandbox(tools), id)
    };
    let helper_temp = tempfile::tempdir()?;
    helpers::install(helper_temp.path())?;
    let helper_bin = helper_temp.path().canonicalize()?.join("bin");
    const SYSTEM: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
    let host = match &driver {
        Driver::Sandbox(Some(root)) => format!("{}/bin:{SYSTEM}", root.display()),
        Driver::Sandbox(None) => SYSTEM.into(),
        Driver::Trusted => std::env::var("PATH").unwrap_or_else(|_| SYSTEM.into()),
    };
    let bin = helper_bin.display();
    let path = format!("{bin}:{host}:{bin}/fallback");
    // Resolve a fixed vocabulary during preflight inside the selected backend.
    // No discovered executable runs. Only names can reach the model.
    let probe = tempfile::tempdir()?;
    let dir = probe.path().canonicalize()?;
    let mut cmd = match &driver {
        Driver::Sandbox(root) => sandbox(
            &dir,
            &dir,
            &dir,
            root.as_deref(),
            Some(&helper_bin),
            None,
            &dir,
        ),
        Driver::Trusted => {
            let mut cmd = Command::new("/bin/bash");
            cmd.env_clear();
            cmd
        }
    };
    let names = [
        "git",
        "rg",
        "grep",
        "patch",
        "apply_patch",
        "python",
        "python3",
        "pytest",
        "node",
        "npm",
        "cargo",
        "go",
        "make",
        "just",
    ];
    let result = cmd
        .current_dir(&dir)
        .env("PATH", &path)
        .args([
            "-c",
            r#"for t do
            p=$(command -v "$t") && [ -f "$p" ] && [ -x "$p" ] && printf '%s\n' "$t"
        done; :"#,
            "probe",
        ])
        .args(names)
        .output()?;
    if !result.status.success() {
        return Err(io::Error::other(
            "shell unavailable. Check execution and sandbox permissions",
        ));
    }
    let found = String::from_utf8_lossy(&result.stdout);
    let tools = names
        .into_iter()
        .filter(|&name| found.lines().any(|s| s == name))
        .collect();
    Ok(Shell {
        driver,
        path,
        tools,
        helper_bin,
        _helpers: Arc::new(helper_temp),
        id,
        timeout: Duration::from_secs(120),
        on_output: None,
    })
}

pub(super) async fn execute(
    shell: &Shell,
    ws: &Workspace,
    command: &str,
    label: &str,
    timeout: Duration,
) -> io::Result<Outcome> {
    let tmp = tempfile::tempdir()?;
    let temp = tmp.path().canonicalize()?;
    let work = ws.root().canonicalize()?;
    let (run, _) = label.split_once('/').ok_or(io::ErrorKind::InvalidInput)?;
    let logs = ws.outputs().join(run).canonicalize()?;
    let mut cmd = match &shell.driver {
        Driver::Sandbox(tools) => {
            let git = ws
                .git
                .as_ref()
                .map(|g| g.path().canonicalize())
                .transpose()?;
            sandbox(
                &work,
                &logs,
                &temp,
                tools.as_deref(),
                Some(&shell.helper_bin),
                git.as_deref(),
                &work,
            )
        }
        Driver::Trusted => Command::new("/bin/bash"),
    };
    if shell.trusted() {
        cmd.env_clear();
    } else {
        // A test runner may cache even when its source tree is read-only.
        cmd.env("XDG_CACHE_HOME", temp.join("cache"))
            .env("TMP", &temp)
            .env("TEMP", &temp)
            .env(
                "PYTEST_ADDOPTS",
                format!(
                    "-o 'cache_dir={}/pytest-cache'",
                    temp.to_string_lossy().replace('\'', "'\\''")
                ),
            );
    }
    cmd.current_dir(&work)
        .env("PATH", &shell.path)
        .env("HOME", &temp)
        .env("TMPDIR", &temp)
        .env("LANG", "en_US.UTF-8")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("JEEVES_OUTPUTS", &logs)
        .stdin(Stdio::null())
        .args(["-c", command]);
    shell.attach(cmd, ws, label, timeout).await
}
