//! Lightweight per-session workspace checkpoints backed by the host's Git.
//! The project folder is never initialized or modified with a `.git` directory;
//! a separate private Git directory stores snapshots of the selected work tree.
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub(super) const MAX_FILE_BYTES: u64 = 1024 * 1024;
const ALWAYS_LEFT_OUT: &[&str] = &[
    "node_modules/",
    ".venv/",
    "venv/",
    "__pycache__/",
    "*.pyc",
    ".mypy_cache/",
    ".pytest_cache/",
    ".ruff_cache/",
    ".tox/",
    ".DS_Store",
];

/// These nonblocking locks guard both session and workspace writers.
/// A concurrently spawned child can hold a duplicate descriptor until exec.
/// Explicitly unlock on release so the next turn never waits for that close.
pub(crate) struct Writer(std::fs::File);

impl Writer {
    pub(crate) fn claim(path: PathBuf, kind: &str) -> io::Result<Self> {
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)?;
        match lock.try_lock() {
            Ok(()) => Ok(Self(lock)),
            Err(std::fs::TryLockError::WouldBlock) => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("{kind} already in use"),
            )),
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub struct Snapshots {
    git_dir: PathBuf,
    cwd: PathBuf,
    /// A positive result from Git discovery, never inferred from a missing .git file.
    pub no_repository: bool,
}

impl Snapshots {
    pub fn location(data_dir: &Path, cwd: &Path) -> io::Result<Self> {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        use std::hash::{Hash, Hasher};
        let cwd = cwd.canonicalize()?;
        cwd.hash(&mut hash);
        let git_dir = data_dir.join(format!("{:016x}", hash.finish()));
        std::fs::create_dir_all(&git_dir)?;
        Ok(Self {
            git_dir,
            cwd,
            no_repository: false,
        })
    }

    pub fn open(data_dir: &Path, cwd: &Path) -> io::Result<Self> {
        let mut snapshots = Self::location(data_dir, cwd)?;
        snapshots.initialize()?;
        Ok(snapshots)
    }

    pub fn initialize(&mut self) -> io::Result<()> {
        let snapshots = self;
        let _lock = snapshots.lock()?;
        if !snapshots.git_dir.join("HEAD").is_file() {
            let output = Command::new("git")
                .arg(format!("--git-dir={}", snapshots.git_dir.display()))
                .args(["init", "--bare", "--quiet"])
                .current_dir(&snapshots.cwd)
                .output()?;
            if !output.status.success() {
                return Err(io::Error::other(format!(
                    "git snapshot init failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
        }
        snapshots.ensure_excludes()?;
        snapshots.borrow_objects();
        let workdir = snapshots.git_dir.join("workdir");
        if !workdir.is_file() {
            let _ = std::fs::write(
                &workdir,
                format!(
                    "{}\n",
                    snapshots
                        .cwd
                        .canonicalize()
                        .unwrap_or_else(|_| snapshots.cwd.clone())
                        .display()
                ),
            );
        }
        Ok(())
    }

    fn ensure_excludes(&self) -> io::Result<()> {
        let info = self.git_dir.join("info");
        std::fs::create_dir_all(&info)?;
        let path = info.join("exclude");
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        let mut additions = String::new();
        for pattern in ALWAYS_LEFT_OUT {
            if !existing.lines().any(|line| line == *pattern) {
                additions.push_str(pattern);
                additions.push('\n');
            }
        }
        if !additions.is_empty() {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)?;
            file.write_all(additions.as_bytes())?;
        }
        Ok(())
    }

    /// In a project Git repository read objects from it instead of storing a
    /// second copy; the project repository is never written to.
    fn borrow_objects(&mut self) {
        self.no_repository = false;
        let Ok(output) = Command::new("git")
            .env("LC_ALL", "C")
            .args([
                "-c",
                "core.fsmonitor=false",
                "rev-parse",
                "--git-common-dir",
            ])
            .current_dir(&self.cwd)
            .output()
        else {
            return;
        };
        if !output.status.success() {
            // Neither an inaccessible repository nor another discovery error
            // proves absence. Never send raw Git diagnostics to the model.
            self.no_repository = output.status.code() == Some(128)
                && output
                    .stderr
                    .starts_with(b"fatal: not a git repository (or any")
                && std::env::var_os("GIT_DIR").is_none();
            return;
        }
        let common = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if common.is_empty() {
            return;
        }
        let objects = if Path::new(&common).is_absolute() {
            PathBuf::from(&common)
        } else {
            self.cwd.join(&common)
        }
        .join("objects");
        let Ok(objects) = objects.canonicalize() else {
            return;
        };
        let ours = self.git_dir.join("objects");
        if objects == ours.canonicalize().unwrap_or_else(|_| ours.clone()) {
            return;
        }
        let info = ours.join("info");
        if std::fs::create_dir_all(&info).is_err() {
            return;
        }
        let alternates = info.join("alternates");
        let line = objects.to_string_lossy().into_owned();
        let existing = std::fs::read_to_string(&alternates).unwrap_or_default();
        if !existing.lines().any(|item| item.trim() == line) {
            let _ = std::fs::write(&alternates, format!("{line}\n"));
        }
    }

    /// Append literal ignore patterns for files over the size limit and for
    /// nested repositories, matching what the snapshot commit leaves out.
    fn exclude_large_and_nested(&self) -> io::Result<usize> {
        fn escape_gitignore(path: &str) -> String {
            let mut out = String::with_capacity(path.len() + 1);
            for ch in path.chars() {
                if matches!(ch, '\\' | '*' | '?' | '[' | ']' | '!' | '#') {
                    out.push('\\');
                }
                out.push(ch);
            }
            out
        }
        fn skip_dir(name: &str) -> bool {
            matches!(
                name,
                ".git"
                    | "node_modules"
                    | ".venv"
                    | "venv"
                    | "__pycache__"
                    | ".mypy_cache"
                    | ".pytest_cache"
                    | ".ruff_cache"
                    | ".tox"
            )
        }
        let mut patterns = Vec::new();
        let mut files = 0;
        let mut stack = vec![self.cwd.clone()];
        while let Some(folder) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&folder) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(meta) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                let name = entry.file_name().to_string_lossy().into_owned();
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.is_dir() {
                    if skip_dir(&name) {
                        continue;
                    }
                    if path.join(".git").exists() {
                        if let Ok(relative) = path.strip_prefix(&self.cwd) {
                            patterns.push(format!(
                                "/{}/",
                                escape_gitignore(relative.to_string_lossy().as_ref())
                            ));
                        }
                        continue;
                    }
                    stack.push(path);
                } else if meta.is_file() {
                    files += 1;
                    if name.ends_with(".pyc") || name == ".DS_Store" {
                        continue;
                    }
                    if meta.len() > MAX_FILE_BYTES
                        && let Ok(relative) = path.strip_prefix(&self.cwd)
                    {
                        patterns.push(format!(
                            "/{}",
                            escape_gitignore(relative.to_string_lossy().as_ref())
                        ));
                    }
                }
            }
        }
        if patterns.is_empty() {
            return Ok(files);
        }
        use std::io::Write;
        let info = self.git_dir.join("info");
        std::fs::create_dir_all(&info)?;
        let path = info.join("exclude");
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        let mut additions = String::new();
        for pattern in patterns {
            if !existing.lines().any(|line| line == pattern) {
                additions.push_str(&pattern);
                additions.push('\n');
            }
        }
        if !additions.is_empty() {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)?;
            file.write_all(additions.as_bytes())?;
        }
        Ok(files)
    }

    pub fn turn_guard(&self) -> io::Result<Writer> {
        Writer::claim(self.git_dir.join("turn.lock"), "workspace")
    }

    pub fn lock(&self) -> io::Result<std::fs::File> {
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.git_dir.join("workspace.lock"))?;
        lock.lock()?;
        Ok(lock)
    }

    fn git(&self) -> Command {
        // Scope configuration to our private Git calls. No per-setting processes
        // on first use, and a cancelled initialization can't leave a partial config.
        let mut git = Command::new("git");
        git.args([
            "-c",
            "user.name=Jeeves",
            "-c",
            "user.email=jeeves@localhost",
            "-c",
            "core.autocrlf=false",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotePath=false",
            "-c",
            "commit.gpgsign=false",
        ])
        .arg(format!("--git-dir={}", self.git_dir.display()))
        .arg(format!("--work-tree={}", self.cwd.display()))
        .env("GIT_LITERAL_PATHSPECS", "1")
        .current_dir(&self.cwd);
        git
    }

    fn run(&self, args: &[&str]) -> io::Result<Output> {
        let output = self.git().args(args).output()?;
        if !output.status.success() {
            return Err(io::Error::other(format!(
                "git snapshot failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(output)
    }

    /// An unchanged tree can safely reuse the previous revision.
    pub fn commit(&self, message: &str) -> io::Result<String> {
        let _lock = self.lock()?;
        self.commit_locked(message)
    }

    pub fn commit_locked(&self, message: &str) -> io::Result<String> {
        match self.clean_head()? {
            Some(head) => Ok(head),
            None => self.capture(message),
        }
    }

    /// Compare only the files covered by snapshots. Never create a revision
    /// just to display, or to validate, a receipt.
    pub(crate) fn matches(&self, revision: &str) -> io::Result<bool> {
        let _lock = self.lock()?;
        Ok(self.clean_head()?.as_deref() == Some(revision))
    }

    fn clean_head(&self) -> io::Result<Option<String>> {
        if self.git_dir.join("index").is_file()
            && self
                .run(&["status", "--porcelain=v1", "-z", "--untracked-files=normal"])?
                .stdout
                .is_empty()
        {
            let head = self.run(&["rev-parse", "--verify", "HEAD^{commit}"])?;
            return Ok(Some(
                String::from_utf8_lossy(&head.stdout).trim().to_owned(),
            ));
        }
        Ok(None)
    }

    fn capture(&self, message: &str) -> io::Result<String> {
        let files = self.exclude_large_and_nested()?;
        if self.no_repository && files >= 512 && !self.git_dir.join("index").exists() {
            // Optional object cache only. The real index, modes, filters, tree
            // and revision always come from the same add/commit as on warm runs.
            let _ = self.pack_initial_objects();
        }
        self.run(&["add", "-A", "--", "."])?;
        self.run(&[
            "commit",
            "--allow-empty",
            "--quiet",
            "--no-verify",
            "-m",
            message,
        ])?;
        let output = self.run(&["rev-parse", "HEAD"])?;
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    /// Avoid creating thousands of loose objects on the first snapshot of
    /// an unpacked workspace. Never pre-store the input of a clean filter.
    fn pack_initial_objects(&self) -> io::Result<()> {
        use std::process::Stdio;

        let paths = self
            .git()
            .env("GIT_LITERAL_PATHSPECS", "0")
            .args(["ls-files", "--others", "--exclude-standard", "-z", "--"])
            .arg(":(attr:!filter !working-tree-encoding !ident !text !eol !crlf)")
            .output()?;
        if !paths.status.success() || paths.stdout.is_empty() {
            return Ok(());
        }
        let mut child = self
            .git()
            .args(["-c", "core.compression=1"])
            .args(["fast-import", "--quiet", "--done"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let result = self.write_initial_tree(&paths.stdout, io::BufWriter::new(stdin));
        // Close the pipe and reap the child even if reading a workspace file failed.
        let status = child.wait()?;
        result?;
        if !status.success() {
            return Err(io::Error::other("snapshot object packing failed"));
        }
        Ok(())
    }

    fn write_initial_tree(&self, paths: &[u8], mut out: impl io::Write) -> io::Result<()> {
        use std::io::Read;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        // Seed both trees and blobs. Reset the temporary branch before finishing.
        writeln!(
            out,
            "commit refs/jeeves/seed\ncommitter Jeeves <jeeves@localhost> 1 +0000\ndata 0\n"
        )?;
        let mut bytes = Vec::new();
        for name in paths
            .split(|&b| b == 0)
            .filter_map(|s| std::str::from_utf8(s).ok())
        {
            // Only unquoted, single-line fast-import paths. Git add handles all others.
            if name.is_empty() || name.contains(['"', '\\']) || name.chars().any(char::is_control) {
                continue;
            }
            let Ok(Some(meta)) = FileVersion::metadata(&self.cwd, name) else {
                continue;
            };
            if meta.len() > MAX_FILE_BYTES {
                continue;
            }
            let file = std::fs::File::options()
                .read(true)
                .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
                .open(self.cwd.join(name))?;
            bytes.clear();
            file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_FILE_BYTES {
                continue;
            }
            let mode = if meta.permissions().mode() & 0o100 != 0 {
                "100755"
            } else {
                "100644"
            };
            writeln!(out, "M {mode} inline {name}\ndata {}", bytes.len())?;
            out.write_all(&bytes)?;
            out.write_all(b"\n")?;
        }
        writeln!(out, "\nreset refs/jeeves/seed\n\ndone")?;
        out.flush()
    }

    pub fn diff(&self, before: &str, after: &str) -> io::Result<String> {
        let output = self.run(&["diff", "--no-color", before, after])?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    // Match the reversible path list, including both sides of a rename, and leave UTF-8 readable.
    pub(crate) fn review_diff(&self, before: &str, after: &str) -> io::Result<String> {
        let output = self.run(&[
            "-c",
            "core.quotePath=false",
            "diff",
            "--no-color",
            "--no-renames",
            before,
            after,
            "--",
        ])?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    pub fn diff_path(&self, before: &str, after: &str, path: &str) -> io::Result<String> {
        let output = self.run(&["diff", "--no-color", before, after, "--", path])?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Disable rename detection so a move always has two independently reversible paths.
    pub fn changed_files(&self, before: &str, after: &str) -> io::Result<Vec<(String, String)>> {
        let output = self.run(&[
            "diff",
            "--no-renames",
            "--name-status",
            "-z",
            before,
            after,
            "--",
        ])?;
        let text = std::str::from_utf8(&output.stdout).map_err(io::Error::other)?;
        let mut fields = text.split_terminator('\0');
        let mut files = Vec::new();
        while let Some(status) = fields.next() {
            let path = fields.next().ok_or(io::ErrorKind::InvalidData)?;
            if !matches!(status, "A" | "D" | "M" | "T") || path.is_empty() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            files.push((status.to_owned(), path.to_owned()));
        }
        Ok(files)
    }

    /// Only an empty listing at a valid revision proves absence. A Git error
    /// must never authorize removal of a local file.
    pub fn version(&self, revision: &str, path: &str) -> io::Result<Option<FileVersion>> {
        if !matches!(revision.len(), 40 | 64) || !revision.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let listing = self.run(&["ls-tree", "-z", revision, "--", path])?;
        if listing.stdout.is_empty() {
            return Ok(None);
        }
        let executable = if listing.stdout.starts_with(b"100755 blob ") {
            true
        } else if listing.stdout.starts_with(b"100644 blob ") {
            false
        } else {
            return Err(io::Error::other(format!(
                "cannot safely restore non-regular file {path}"
            )));
        };
        let bytes = self
            .run(&["cat-file", "blob", &format!("{revision}:{path}")])?
            .stdout;
        Ok(Some(FileVersion { bytes, executable }))
    }

    /// Line-level three-way merge of two versions sharing a base. Returns
    /// `Some(merged)` when the merge is clean and `None` when both sides
    /// changed overlapping lines (or content cannot be merged as text).
    pub fn merge_three(
        &self,
        base: Option<&[u8]>,
        ours: &[u8],
        theirs: &[u8],
    ) -> io::Result<Option<Vec<u8>>> {
        if [base.unwrap_or(&[]), ours, theirs]
            .iter()
            .any(|bytes| bytes[..bytes.len().min(8192)].contains(&0))
        {
            return Ok(None);
        }
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let base_path = dir.join("base");
        let ours_path = dir.join("ours");
        let theirs_path = dir.join("theirs");

        std::fs::write(&base_path, base.unwrap_or(&[]))?;
        std::fs::write(&ours_path, ours)?;
        std::fs::write(&theirs_path, theirs)?;
        let output = Command::new("git")
            .args([
                "merge-file",
                "-p",
                "--no-diff3",
                ours_path.to_string_lossy().as_ref(),
                base_path.to_string_lossy().as_ref(),
                theirs_path.to_string_lossy().as_ref(),
            ])
            .output()?;
        match output.status.code().unwrap_or(2) {
            0 => Ok(Some(output.stdout)),
            1 => Ok(None),
            _ => Err(io::Error::other(format!(
                "git merge-file failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileVersion {
    pub bytes: Vec<u8>,
    pub executable: bool,
}

impl FileVersion {
    pub(super) fn metadata(root: &Path, path: &str) -> io::Result<Option<std::fs::Metadata>> {
        if path.is_empty()
            || Path::new(path)
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut full = root.to_owned();
        for part in Path::new(path).components() {
            let std::path::Component::Normal(name) = part else {
                return Err(io::ErrorKind::InvalidInput.into());
            };
            full.push(name);
            match full.symlink_metadata() {
                Ok(meta) if meta.is_symlink() => {
                    return Err(io::Error::other(format!("symlink in {path}")));
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e),
            }
        }
        let meta = full.symlink_metadata()?;
        if !meta.is_file() {
            return Err(io::Error::other(format!("not a regular file: {path}")));
        }
        Ok(Some(meta))
    }

    pub fn read(root: &Path, path: &str) -> io::Result<Option<Self>> {
        use std::os::unix::fs::PermissionsExt;
        let Some(meta) = Self::metadata(root, path)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            bytes: std::fs::read(root.join(path))?,
            executable: meta.permissions().mode() & 0o100 != 0,
        }))
    }

    pub fn replace(
        root: &Path,
        path: &str,
        expected: &Option<Self>,
        next: &Option<Self>,
    ) -> io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        if &Self::read(root, path)? != expected {
            return Err(io::Error::other(format!("workspace changed: {path}")));
        }
        let file = root.join(path);
        let Some(next) = next else {
            return std::fs::remove_file(file);
        };
        let parent = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
        std::fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(&next.bytes)?;
        let mode = match file.symlink_metadata() {
            Ok(meta) => meta.permissions().mode() & 0o777,
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0o600,
            Err(e) => return Err(e),
        };
        let mode = if next.executable {
            mode | 0o100
        } else {
            mode & !0o111
        };
        tmp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(mode))?;
        tmp.as_file().sync_all()?;
        if expected.is_some() {
            tmp.persist(file)?;
        } else {
            tmp.persist_noclobber(file)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cold_pack_matches_plain_git_and_skips_filtered_and_ignored_bytes() -> io::Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir()?;
        let work = root.path().join("work");
        std::fs::create_dir(&work)?;
        for i in 0..513 {
            std::fs::write(work.join(format!("item-{i}")), format!("item {i}"))?;
        }
        std::fs::write(work.join(".gitignore"), "excluded\n")?;
        std::fs::write(work.join(".gitattributes"), "secret filter=redact\n")?;
        std::fs::write(work.join("secret"), "private input")?;
        std::fs::write(work.join("excluded"), "ignored input")?;
        std::fs::write(work.join("odd\nname"), "data\n\ndone\n")?;
        std::fs::write(work.join("例 子"), "file\n")?;
        std::fs::set_permissions(work.join("例 子"), std::fs::Permissions::from_mode(0o755))?;
        symlink("excluded", work.join("link"))?;
        let packed = Snapshots::open(&root.path().join("packed"), &work)?;
        let mut plain = Snapshots::open(&root.path().join("plain"), &work)?;
        plain.no_repository = false;
        for store in [&packed, &plain] {
            store.run(&["config", "filter.redact.clean", "sed s/private/public/"])?;
        }
        packed.pack_initial_objects()?;
        assert!(packed.run(&["for-each-ref"])?.stdout.is_empty());
        for path in ["item-0", "secret", "excluded", "odd\nname"] {
            let id = packed.run(&["hash-object", "--no-filters", path])?;
            assert_eq!(
                packed
                    .run(&["cat-file", "-e", String::from_utf8_lossy(&id.stdout).trim()])
                    .is_ok(),
                path == "item-0",
                "{path:?}"
            );
        }
        packed.commit("before")?;
        plain.commit("before")?;
        let tree = ["rev-parse", "HEAD^{tree}"];
        assert_eq!(packed.run(&tree)?.stdout, plain.run(&tree)?.stdout);
        assert!(
            packed
                .run(&["for-each-ref", "refs/jeeves"])?
                .stdout
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn writer_release_does_not_depend_on_closing_inherited_descriptors() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("writer.lock");
        let owner = Writer::claim(path.clone(), "session")?;
        let duplicate = owner.0.try_clone()?;
        assert!(
            matches!(Writer::claim(path.clone(), "session"), Err(e) if e.kind() == io::ErrorKind::WouldBlock)
        );
        drop(owner);
        let _next = Writer::claim(path.clone(), "session")?;
        drop(duplicate);
        assert!(Writer::claim(path, "session").is_err());
        Ok(())
    }

    #[test]
    fn snapshots_capture_diff_and_restore_worktree() -> std::io::Result<()> {
        let root = tempfile::tempdir()?;
        let work = root.path().join("work");
        let data = root.path().join("data");
        std::fs::create_dir_all(&work)?;
        std::fs::write(work.join("a.txt"), "one\n")?;
        let snapshots = Snapshots::open(&data, &work)?;
        let before = snapshots.commit("before")?;
        assert_eq!(before, snapshots.commit("unchanged")?);
        std::fs::write(work.join("a.txt"), "two\n")?;
        std::fs::write(work.join("b.txt"), "new\n")?;
        let after = snapshots.commit("after")?;
        assert_ne!(before, after);
        let diff = snapshots.diff(&before, &after)?;
        assert!(diff.contains("a.txt") && diff.contains("b.txt"), "{diff}");
        for (_, path) in snapshots.changed_files(&before, &after)? {
            FileVersion::replace(
                &work,
                &path,
                &snapshots.version(&after, &path)?,
                &snapshots.version(&before, &path)?,
            )?;
        }
        assert_eq!(std::fs::read_to_string(work.join("a.txt"))?, "one\n");
        assert!(!work.join("b.txt").exists());
        Ok(())
    }

    #[test]
    #[ignore = "paired snapshot benchmark on synthetic files"]
    fn snapshot_measurement() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let work = dir.path().join("work");
        std::fs::create_dir(&work)?;
        for i in 0..1000 {
            std::fs::write(work.join(format!("source-{i}.rs")), format!("// {i}"))?;
        }
        let snapshots = Snapshots::open(&dir.path().join("data"), &work)?;
        let _lock = snapshots.lock()?;
        let mut head = snapshots.capture("initial")?;
        let mut full = Vec::new();
        let mut reused = Vec::new();
        for i in 0..9 {
            for old in [i % 2 == 0, i % 2 != 0] {
                let t = std::time::Instant::now();
                if old {
                    head = snapshots.capture("full")?;
                    full.push(t.elapsed().as_micros());
                } else {
                    assert_eq!(snapshots.commit_locked("unchanged")?, head);
                    reused.push(t.elapsed().as_micros());
                }
            }
        }
        std::fs::write(work.join("fresh"), "new")?;
        assert_ne!(head, snapshots.commit_locked("untracked")?);
        full.sort_unstable();
        reused.sort_unstable();
        println!(
            "snapshot files=1000 pairs=9 full_median_us={} unchanged_median_us={}",
            full[4], reused[4]
        );
        Ok(())
    }

    #[test]
    fn snapshots_leave_out_generated_dirs_and_large_files() -> std::io::Result<()> {
        let root = tempfile::tempdir()?;
        let work = root.path().join("work");
        let data = root.path().join("data");
        std::fs::create_dir_all(work.join("node_modules/pkg"))?;
        std::fs::create_dir_all(work.join("nested/.git"))?;
        std::fs::write(work.join("node_modules/pkg/index.js"), "x")?;
        std::fs::write(work.join("nested/file.txt"), "nested")?;
        std::fs::write(work.join("small.txt"), "one\n")?;
        std::fs::write(work.join("big.bin"), vec![b'x'; (1024 * 1024) + 1])?;
        let snapshots = Snapshots::open(&data, &work)?;
        let before = snapshots.commit("before")?;
        std::fs::write(work.join("small.txt"), "two\n")?;
        std::fs::write(work.join("node_modules/pkg/index.js"), "changed")?;
        std::fs::write(work.join("nested/file.txt"), "changed")?;
        std::fs::write(work.join("big.bin"), vec![b'y'; (1024 * 1024) + 2])?;
        let after = snapshots.commit("after")?;
        let changed: Vec<String> = snapshots
            .changed_files(&before, &after)?
            .into_iter()
            .map(|(_, path)| path)
            .collect();
        assert_eq!(changed, vec!["small.txt".to_owned()]);
        assert_eq!(
            std::fs::read(work.join("big.bin"))?.len(),
            (1024 * 1024) + 2
        );
        Ok(())
    }
}
