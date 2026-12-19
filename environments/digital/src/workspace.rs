use rustix::fs::{CWD, Mode, OFlags, RenameFlags, open, renameat_with};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File, Permissions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use tempfile::{Builder, TempDir};

const MAX_ENTRIES: usize = 100_000;
const MAX_BYTES: u64 = 1 << 30;
const MAX_DEPTH: usize = 64;

pub struct Workspace {
    source: PathBuf,
    private: PathBuf,
    _temporary: Option<TempDir>,
    root: PathBuf,
    outputs: PathBuf,
    pub(super) git: Option<Arc<TempDir>>,
}
fn private_dir(parent: &Path) -> io::Result<TempDir> {
    Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(parent)
}
fn excluded(name: &[u8]) -> bool {
    name.eq_ignore_ascii_case(b".git")
        || name.eq_ignore_ascii_case(b".env")
        || name
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case(b".env."))
}
fn checked_source(source: &Path) -> io::Result<PathBuf> {
    let source: PathBuf = source.components().collect();
    if !source.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("expected a directory without a link"));
    }
    let source = source.canonicalize()?;
    if source
        .file_name()
        .is_some_and(|n| excluded(n.as_encoded_bytes()))
    {
        return Err(io::Error::other("excluded source directory"));
    }
    Ok(source)
}
impl Workspace {
    pub fn new(source: &Path) -> io::Result<Self> {
        let source = checked_source(source)?;
        let temp = std::env::temp_dir().canonicalize()?;
        if temp.starts_with(&source) {
            return Err(io::Error::other("temporary directory inside source"));
        }
        let private = private_dir(&temp)?;
        let (root, outputs) = (private.path().join("work"), private.path().join("outputs"));
        copy_tree(&source, &root, true)?;
        fs::create_dir(&outputs)?;
        Ok(Self {
            source,
            private: private.path().to_path_buf(),
            _temporary: Some(private),
            root,
            outputs,
            git: None,
        })
    }
    /// Open a host-owned persistent work tree in a private `0700` directory.
    /// Only creation imports files; reopening requires the same source metadata.
    pub fn persistent(source: &Path, directory: &Path, create: bool) -> io::Result<Self> {
        let source = checked_source(source)?;
        let private = directory.canonicalize()?;
        if !directory.symlink_metadata()?.is_dir()
            || directory.metadata()?.mode() & 0o077 != 0
            || private.starts_with(&source)
            || source.starts_with(&private)
        {
            return Err(io::Error::other("invalid persistent directory"));
        }
        let (root, outputs) = (private.join("work"), private.join("outputs"));
        if create {
            copy_tree(&source, &root, true)?;
            fs::create_dir(&outputs)?;
        }
        if !root.symlink_metadata()?.is_dir() || !outputs.symlink_metadata()?.is_dir() {
            return Err(io::Error::other("invalid persistent workspace"));
        }
        Ok(Self {
            source,
            private,
            _temporary: None,
            root,
            outputs,
            git: None,
        })
    }
    pub fn source(&self) -> &Path {
        &self.source
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn outputs(&self) -> &Path {
        &self.outputs
    }
    /// Fresh test tree and logs, sharing only the read-only initial Git snapshot.
    pub fn verification_copy(&self) -> io::Result<Self> {
        let mut copy = Self::new(self.root())?;
        copy.git.clone_from(&self.git);
        Ok(copy)
    }
    /// Each run stores its logs under this host-owned output handle.
    pub fn start_run(&self) -> io::Result<String> {
        let run = Builder::new().prefix("run-").tempdir_in(&self.outputs)?;
        Ok(run
            .keep()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned())
    }
    pub fn save_outputs(&self, run: &str, reports: &Path) -> io::Result<()> {
        if !run.starts_with("run-") || !run.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(io::Error::other("invalid run identifier"));
        }
        let reports = reports.canonicalize()?;
        if reports.starts_with(&self.source) || reports.starts_with(&self.private) {
            return Err(io::Error::other(
                "report directory overlaps workspace or source",
            ));
        }
        let dest = reports.join("outputs");
        if !dest.try_exists()? {
            fs::create_dir(&dest)?;
        }
        if !dest.symlink_metadata()?.is_dir() {
            return Err(io::Error::other("invalid output directory"));
        }
        let source = self.outputs.join(run);
        let target = dest.join(run);
        if target.try_exists()? {
            return Self::verify_export(&target, &digest(&source)?);
        }
        let stage = private_dir(&dest)?;
        let copy = stage.path().join("copy");
        copy_tree(&source, &copy, false)?;
        Self::publish(&copy, &target, &digest(&source)?)
    }
    /// Full content/permission revision over every imported entry. Deterministic
    /// regardless of directory traversal order because entries are sorted first.
    pub fn revision(&self) -> io::Result<String> {
        digest(&self.root)
    }
    pub fn revision_except(&self, paths: &[String]) -> io::Result<String> {
        digest_except(&self.root, paths)
    }
    pub(super) fn stamp_snapshot(&self) -> io::Result<(String, Files)> {
        let mut tree = Sha256::new();
        let mut files = Vec::new();
        for entry in manifest(&self.root, false)? {
            entry.stamp_into(&mut tree)?;
            if entry.size.is_some() {
                files.push(FileInfo {
                    path: entry.path,
                    stamp: entry.stamp,
                    mode: entry.mode,
                });
            }
        }
        Ok((format!("{:x}", tree.finalize()), Files(files)))
    }
    /// Check an already exported tree without applying import filters again.
    pub fn verify_export(root: &Path, expected: &str) -> io::Result<()> {
        if digest(root)? != expected {
            return Err(io::Error::other("changed export"));
        }
        Ok(())
    }
    /// Publish a verified tree exclusively; never replaces an existing path.
    pub fn publish(tree: &Path, destination: &Path, expected: &str) -> io::Result<()> {
        Self::verify_export(tree, expected)?;
        renameat_with(CWD, tree, CWD, destination, RenameFlags::NOREPLACE)?;
        Ok(())
    }
    /// Publish a complete verified copy. No fallback replaces an occupied path.
    pub fn export(&self, expected: &str, destination: &Path) -> io::Result<()> {
        let name = destination
            .file_name()
            .ok_or_else(|| io::Error::other("missing destination name"))?;
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()?;
        let staging = self.prepare_export(expected, &parent)?;
        Self::publish(&staging.path().join("tree"), &parent.join(name), expected)
    }
    /// Create a private verified tree under `parent` while hashing the exact
    /// bytes copied; publication separately rechecks the exported digest.
    pub fn prepare_export(&self, expected: &str, parent: &Path) -> io::Result<TempDir> {
        let parent = parent.canonicalize()?;
        if parent.starts_with(&self.source) || parent.starts_with(&self.private) {
            return Err(io::Error::other("destination overlaps workspace or source"));
        }
        let staging = private_dir(&parent)?;
        let tree = staging.path().join("tree");
        let mut hash = Sha256::new();
        copy_entries(
            &self.root,
            &tree,
            &manifest(&self.root, false)?,
            Some(&mut hash),
        )?;
        if format!("{:x}", hash.finalize()) != expected {
            return Err(io::Error::other("workspace revision changed"));
        }
        Ok(staging)
    }
}
type Stamp = (u64, u64, u32, u64, u64, i64, i64, i64, i64);
struct Entry {
    path: PathBuf,
    mode: u32,
    size: Option<u64>,
    stamp: Stamp,
}
fn stamp(meta: &fs::Metadata) -> Stamp {
    (
        meta.dev(),
        meta.ino(),
        meta.mode(),
        meta.nlink(),
        meta.len(),
        meta.ctime(),
        meta.ctime_nsec(),
        meta.mtime(),
        meta.mtime_nsec(),
    )
}
fn invalid(path: &Path, why: &str) -> io::Error {
    let name: String = format!("{path:?}").chars().take(192).collect();
    io::Error::new(io::ErrorKind::InvalidData, format!("{why}: {name}"))
}
// Validate the whole filtered tree before any file is opened for copying.
// Large trees distribute top-level subtree scans across a small worker pool;
// entries are sorted afterward for deterministic digest order.
fn manifest(root: &Path, importing: bool) -> io::Result<Vec<Entry>> {
    let base = root.symlink_metadata()?;
    if !base.is_dir() {
        return Err(io::Error::other("invalid workspace root"));
    }
    let device = base.dev();
    let mut entries = Vec::new();
    let mut top = Vec::new();
    let mut root_entries =
        fs::read_dir(root).map_err(|_| invalid(Path::new(""), "unreadable directory"))?;
    let mut budget = MAX_BYTES;
    entries.push(Entry {
        path: PathBuf::new(),
        mode: base.mode() & 0o755,
        size: None,
        stamp: stamp(&base),
    });
    for item in &mut root_entries {
        let item = item?;
        if importing && excluded(item.file_name().as_encoded_bytes()) {
            continue;
        }
        let path = item.path();
        let rel = PathBuf::from(item.file_name());
        let meta = path
            .symlink_metadata()
            .map_err(|_| invalid(&rel, "unreadable entry"))?;
        if meta.dev() != device || meta.mode() & 0o7000 != 0 {
            return Err(invalid(&rel, "unsupported mount or permission bits"));
        }
        if meta.is_dir() {
            if entries.len() >= MAX_ENTRIES {
                return Err(invalid(&rel, "workspace entry or depth limit exceeded"));
            }
            entries.push(Entry {
                path: rel.clone(),
                mode: meta.mode() & 0o755,
                size: None,
                stamp: stamp(&meta),
            });
            top.push((path, rel));
        } else if meta.is_file() && meta.nlink() == 1 {
            budget = budget
                .checked_sub(meta.len())
                .ok_or_else(|| invalid(&rel, "workspace size limit exceeded"))?;
            entries.push(Entry {
                path: rel,
                mode: meta.mode() & 0o755,
                size: Some(meta.len()),
                stamp: stamp(&meta),
            });
        } else {
            return Err(invalid(&rel, "link or special file"));
        }
    }
    if entries.len() > MAX_ENTRIES {
        return Err(invalid(
            Path::new(""),
            "workspace entry or depth limit exceeded",
        ));
    }
    if entries.len() > 1 && top.is_empty() {
        entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        return Ok(entries);
    }
    let workers = std::thread::available_parallelism()
        .map(|n| n.get().min(8))
        .unwrap_or(1)
        .min(top.len().max(1));
    let index = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let error = Mutex::new(None);
    let collected = Mutex::new(Vec::<Entry>::new());
    let budget = Mutex::new(budget);
    let count = AtomicUsize::new(entries.len());
    let top = &top;
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = index.fetch_add(1, Ordering::Relaxed);
                    if i >= top.len() || failed.load(Ordering::Relaxed) {
                        break;
                    }
                    let mut local = Vec::new();
                    let (abs, rel) = &top[i];
                    let result = walk_dir(abs, rel, &mut local, device, importing, &count, &budget);
                    if let Err(e) = result {
                        failed.store(true, Ordering::Relaxed);
                        let mut slot = error.lock().unwrap();
                        if slot.is_none() {
                            *slot = Some(e);
                        }
                        break;
                    }
                    collected.lock().unwrap().extend(local);
                }
            });
        }
    });
    if let Some(e) = error.into_inner().unwrap() {
        return Err(e);
    }
    entries.extend(collected.into_inner().unwrap());
    entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

#[allow(clippy::too_many_arguments)]
// Worker-side recursive scan; entry and byte budgets are shared atomically.
fn walk_dir(
    dir: &Path,
    rel: &Path,
    out: &mut Vec<Entry>,
    device: u64,
    importing: bool,
    count: &AtomicUsize,
    budget: &Mutex<u64>,
) -> io::Result<()> {
    for item in fs::read_dir(dir).map_err(|_| invalid(rel, "unreadable directory"))? {
        let item = item?;
        if importing && excluded(item.file_name().as_encoded_bytes()) {
            continue;
        }
        let path = item.path();
        let child = rel.join(item.file_name());
        if count.load(Ordering::Relaxed) >= MAX_ENTRIES || rel.components().count() >= MAX_DEPTH {
            return Err(invalid(rel, "workspace entry or depth limit exceeded"));
        }
        let meta = path
            .symlink_metadata()
            .map_err(|_| invalid(&child, "unreadable entry"))?;
        if meta.dev() != device || meta.mode() & 0o7000 != 0 {
            return Err(invalid(&child, "unsupported mount or permission bits"));
        }
        if meta.is_dir() {
            count.fetch_add(1, Ordering::Relaxed);
            out.push(Entry {
                path: child.clone(),
                mode: meta.mode() & 0o755,
                size: None,
                stamp: stamp(&meta),
            });
            walk_dir(&path, &child, out, device, importing, count, budget)?;
        } else if meta.is_file() && meta.nlink() == 1 {
            let mut budget = budget.lock().unwrap();
            *budget = budget
                .checked_sub(meta.len())
                .ok_or_else(|| invalid(&child, "workspace size limit exceeded"))?;
            drop(budget);
            count.fetch_add(1, Ordering::Relaxed);
            out.push(Entry {
                path: child,
                mode: meta.mode() & 0o755,
                size: Some(meta.len()),
                stamp: stamp(&meta),
            });
        } else {
            return Err(invalid(&child, "link or special file"));
        }
    }
    Ok(())
}

// Copy or hash an opened regular file while verifying its identity and exact
// length. An extra byte check catches growth during the snapshot.
fn transfer(path: &Path, size: u64, output: &mut impl Write, buffer: &mut [u8]) -> io::Result<()> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let mut file = File::from(open(path, flags, Mode::empty())?);
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() != size || meta.mode() & 0o7000 != 0 {
        return Err(io::Error::other("file changed during snapshot"));
    }
    let mut left = size;
    while left > 0 {
        let want = left.min(buffer.len() as u64) as usize;
        let n = file.read(&mut buffer[..want])?;
        if n == 0 {
            return Err(io::Error::other("file changed during snapshot"));
        }
        output.write_all(&buffer[..n])?;
        left -= n as u64;
    }
    let mut extra = [0u8; 1];
    if file.read(&mut extra)? != 0 {
        return Err(io::Error::other("file changed during snapshot"));
    }
    Ok(())
}
fn copy_tree(source: &Path, target: &Path, importing: bool) -> io::Result<()> {
    copy_entries(source, target, &manifest(source, importing)?, None)
}
struct Hashed<'a, W>(&'a mut W, &'a mut Sha256);
impl<W: Write> Write for Hashed<'_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = self.0.write(data)?;
        self.1.update(&data[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
// Import unprincipled trees in parallel for large entry sets while preserving
// deterministic digest order when hashing. File permissions are applied in the
// worker so the final serial pass only touches directories.
fn copy_entries(
    source: &Path,
    target: &Path,
    entries: &[Entry],
    mut hash: Option<&mut Sha256>,
) -> io::Result<()> {
    if hash.is_some() || entries.len() < 64 {
        let mut buffer = [0u8; 16384];
        for entry in entries {
            if let Some(h) = hash.as_deref_mut() {
                entry.header(h)?;
            }
            let destination = target.join(&entry.path);
            if let Some(size) = entry.size {
                let mut file = File::create_new(destination)?;
                let src = source.join(&entry.path);
                if let Some(h) = hash.as_deref_mut() {
                    transfer(&src, size, &mut Hashed(&mut file, h), &mut buffer)?;
                } else {
                    transfer(&src, size, &mut file, &mut buffer)?;
                }
                file.set_permissions(Permissions::from_mode(entry.mode))?;
            } else {
                fs::create_dir(destination)?;
            }
        }
    } else {
        for entry in entries.iter().filter(|e| e.size.is_none()) {
            fs::create_dir(target.join(&entry.path))?;
        }
        let workers = std::thread::available_parallelism()
            .map(|n| n.get().min(16))
            .unwrap_or(1);
        let (next, failed, error) = (
            AtomicUsize::new(0),
            AtomicBool::new(false),
            Mutex::new(None),
        );
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    let mut buffer = [0u8; 16384];
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= entries.len() || failed.load(Ordering::Relaxed) {
                            break;
                        }
                        let entry = &entries[i];
                        if let Some(size) = entry.size {
                            let result =
                                File::create_new(target.join(&entry.path)).and_then(|mut file| {
                                    transfer(
                                        &source.join(&entry.path),
                                        size,
                                        &mut file,
                                        &mut buffer,
                                    )?;
                                    file.set_permissions(Permissions::from_mode(entry.mode))
                                });
                            if let Err(e) = result {
                                failed.store(true, Ordering::Relaxed);
                                let mut slot = error.lock().unwrap();
                                if slot.is_none() {
                                    *slot = Some(e);
                                }
                                break;
                            }
                        }
                    }
                });
            }
        });
        if let Some(e) = error.into_inner().unwrap() {
            return Err(e);
        }
    }
    for entry in entries.iter().rev().filter(|e| e.size.is_none()) {
        fs::set_permissions(target.join(&entry.path), Permissions::from_mode(entry.mode))?;
    }
    Ok(())
}
pub(crate) fn digest(root: &Path) -> io::Result<String> {
    digest_except(root, &[])
}
pub(super) fn digest_except(root: &Path, paths: &[String]) -> io::Result<String> {
    let entries = manifest(root, false)?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 16384];
    let skip: HashSet<_> = paths.iter().map(Path::new).collect();
    for entry in &entries {
        if !skip.is_empty() && entry.path.ancestors().any(|p| skip.contains(p)) {
            continue;
        }
        entry.header(&mut hash)?;
        if let Some(size) = entry.size {
            transfer(&root.join(&entry.path), size, &mut hash, &mut buffer)?;
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}
struct FileInfo {
    path: PathBuf,
    stamp: Stamp,
    mode: u32,
}
#[derive(Default)]
pub(super) struct Files(Vec<FileInfo>);
impl Files {
    /// Format at most eight changed paths with a count of omitted remainder.
    /// Modifications/deletions follow the previous snapshot's order; additions
    /// follow the new snapshot, matching the historical receipt rendering.
    pub fn changes(&self, after: &Self) -> String {
        enum Change<'a> {
            M(&'a Path, u32, u32),
            D(&'a Path),
            A(&'a Path),
        }
        let (mut i, mut j) = (0, 0);
        let mut edits = Vec::new();
        while i < self.0.len() && j < after.0.len() {
            let (a, b) = (&self.0[i], &after.0[j]);
            match a.path.cmp(&b.path) {
                std::cmp::Ordering::Equal => {
                    if a.stamp != b.stamp || a.mode != b.mode {
                        edits.push(Change::M(&a.path, a.mode, b.mode));
                    }
                    i += 1;
                    j += 1;
                }
                std::cmp::Ordering::Less => {
                    edits.push(Change::D(&a.path));
                    i += 1;
                }
                std::cmp::Ordering::Greater => j += 1,
            }
        }
        edits.extend(self.0[i..].iter().map(|a| Change::D(&a.path)));
        let added = after
            .0
            .iter()
            .filter(|b| {
                self.0
                    .binary_search_by(|a| a.path.as_path().cmp(b.path.as_path()))
                    .is_err()
            })
            .map(|b| Change::A(&b.path));
        let mut result = String::from("\nChanged:");
        let mut shown = 0;
        let mut remaining = 0;
        for change in edits.into_iter().chain(added) {
            if shown >= 8 {
                remaining += 1;
                continue;
            }
            shown += 1;
            match change {
                Change::M(p, old, new) => {
                    result.push_str(&format!(" M {p:?}"));
                    if old != new {
                        result.push_str(&format!(" (mode {old:04o} -> {new:04o})"));
                    }
                }
                Change::D(p) => result.push_str(&format!(" D {p:?}")),
                Change::A(p) => result.push_str(&format!(" A {p:?}")),
            }
        }
        if remaining != 0 {
            result.push_str(&format!(" (+{remaining} more)"));
        }
        result
    }
}
impl Entry {
    fn stamp_into(&self, hash: &mut impl Write) -> io::Result<()> {
        self.header(hash)?;
        let (dev, ino, mode, nlink, len, ctime, ctime_nsec, mtime, mtime_nsec) = self.stamp;
        let values = [
            dev,
            ino,
            mode as u64,
            nlink,
            len,
            ctime as u64,
            ctime_nsec as u64,
            mtime as u64,
            mtime_nsec as u64,
        ];
        for n in values {
            hash.write_all(&n.to_be_bytes())?;
        }
        Ok(())
    }
    fn header(&self, hash: &mut impl Write) -> io::Result<()> {
        let bytes = self.path.as_os_str().as_encoded_bytes();
        hash.write_all(&(bytes.len() as u64).to_be_bytes())?;
        hash.write_all(bytes)?;
        hash.write_all(&self.mode.to_be_bytes())?;
        hash.write_all(&[u8::from(self.size.is_some())])?;
        if let Some(size) = self.size {
            hash.write_all(&size.to_be_bytes())?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    #[test]
    fn import_limits_isolation_and_persistent_rules() -> io::Result<()> {
        let source = tempfile::tempdir()?;
        let nested = source.path().join("nested");
        fs::create_dir_all(nested.join(".git"))?;
        fs::write(nested.join(".git/config"), "private")?;
        fs::write(nested.join(".env.local"), "private")?;
        fs::write(source.path().join(".env"), "private")?;
        fs::write(nested.join("input"), "original")?;
        assert!(Workspace::new(&nested.join(".git")).is_err());
        let ws = Workspace::new(source.path())?;
        assert!(!ws.root().join("nested/.git").exists() && !ws.root().join(".env").exists());
        assert_eq!(
            fs::read_to_string(ws.root().join("nested/input"))?,
            "original"
        );
        let initial = ws.revision()?;
        fs::write(ws.outputs().join("log"), "output")?;
        assert_eq!(ws.revision()?, initial);
        fs::write(ws.root().join("nested/input"), "modified")?;
        assert_ne!(ws.revision()?, initial);
        let private = private_dir(source.path())?;
        let src = source.path().join("plain");
        fs::create_dir(&src)?;
        fs::write(src.join(".env"), "secret")?;
        let tree = Workspace::persistent(&src, private.path(), true)?;
        assert!(!tree.root().join(".env").exists());
        assert!(Workspace::persistent(&src, private.path(), true).is_err());
        assert_eq!(
            Workspace::persistent(&src, private.path(), false)?.revision()?,
            tree.revision()?
        );
        assert!(Workspace::new(&std::env::temp_dir().canonicalize()?).is_err());
        Ok(())
    }
    #[test]
    fn revisions_track_content_modes_and_reject_links() -> io::Result<()> {
        let source = tempfile::tempdir()?;
        let file = source.path().join("a");
        fs::write(&file, "")?;
        fs::set_permissions(&file, Permissions::from_mode(0o666))?;
        let ws = Workspace::new(source.path())?;
        assert_eq!(ws.root().join("a").metadata()?.mode() & 0o777, 0o644);
        let first = ws.revision()?;
        assert_eq!(first.len(), 64);
        assert_eq!(Workspace::new(source.path())?.revision()?, first);
        let a = ws.root().join("a");
        File::open(&a)?.set_modified(std::time::UNIX_EPOCH)?;
        assert_eq!(ws.revision()?, first);
        fs::set_permissions(&a, Permissions::from_mode(0o755))?;
        assert_ne!(ws.revision()?, first);
        let bad = ws.root().join("bad");
        symlink(&file, &bad)?;
        assert!(ws.revision().is_err());
        fs::remove_file(&bad)?;
        fs::hard_link(&file, &bad)?;
        assert!(ws.revision().is_err());
        fs::remove_file(&bad)?;
        fs::write(&bad, "x")?;
        fs::set_permissions(&bad, Permissions::from_mode(0o5755))?;
        assert!(ws.revision().is_err());
        Ok(())
    }
    #[test]
    fn parallel_import_preserves_file_modes() -> io::Result<()> {
        let source = tempfile::tempdir()?;
        for i in 0..70 {
            let path = source.path().join(format!("f{i:02}.py"));
            fs::write(&path, "x")?;
            let mode = if i % 2 == 0 { 0o755 } else { 0o644 };
            fs::set_permissions(&path, Permissions::from_mode(mode))?;
        }
        let ws = Workspace::new(source.path())?;
        for i in 0..70 {
            let path = ws.root().join(format!("f{i:02}.py"));
            let want = if i % 2 == 0 { 0o755 } else { 0o644 };
            assert_eq!(path.metadata()?.mode() & 0o777, want);
        }
        Ok(())
    }
    #[test]
    fn exports_verify_bytes_and_never_replace() -> io::Result<()> {
        let source = tempfile::tempdir()?;
        let ws = Workspace::new(source.path())?;
        let old = ws.revision()?;
        fs::write(ws.root().join("file"), "result")?;
        let dest = tempfile::tempdir()?;
        let out = dest.path().join("result");
        assert!(ws.export(&old, &out).is_err());
        let current = ws.revision()?;
        for root in [source.path(), ws.root(), ws.outputs()] {
            assert!(ws.export(&current, &root.join("out")).is_err());
        }
        let alias = dest.path().join("alias");
        symlink(source.path(), &alias)?;
        assert!(ws.export(&current, &alias).is_err());
        fs::create_dir(&out)?;
        assert!(ws.export(&current, &out).is_err());
        fs::remove_dir(&out)?;
        ws.export(&current, &out)?;
        assert_eq!(fs::read_to_string(out.join("file"))?, "result");
        assert_eq!(digest(&out)?, current);
        fs::write(out.join("file"), "tamper")?;
        assert!(Workspace::verify_export(&out, &current).is_err());
        Ok(())
    }
}
