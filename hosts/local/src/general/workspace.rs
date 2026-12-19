//! Ownership lives outside project files. All changes to the set of workspace
//! references take the same short, synchronous lock across local processes.
use super::*;
use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;

fn identity(path: &Path) -> io::Result<String> {
    let meta = path.symlink_metadata()?;
    if !meta.is_dir() {
        return Err(invalid("expected a workspace directory"));
    }
    Ok(format!("{}:{}", meta.dev(), meta.ino()))
}

impl GeneralHost {
    pub(super) fn ownership_lock(&self) -> Result<File, String> {
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.inner.general_dir.join("workspace.lock"))
            .map_err(|e| e.to_string())?;
        lock.lock().map_err(|e| e.to_string())?;
        Ok(lock)
    }

    fn workspace_root(&self) -> io::Result<PathBuf> {
        let root = self.inner.general_dir.join("workspaces");
        identity(&root)?;
        root.canonicalize()
    }

    fn owner_path(&self, id: &str) -> io::Result<PathBuf> {
        self.session_path(id)?;
        Ok(self.inner.general_dir.join("workspace-owners").join(id))
    }

    pub(super) fn register_workspace(&self, id: &str, path: &Path) -> io::Result<()> {
        let owner = self.owner_path(id)?;
        fs::create_dir_all(owner.parent().unwrap())?;
        fs::write(owner, identity(path)?)
    }

    fn owned_workspace(&self, id: &str) -> io::Result<PathBuf> {
        let owner = self.owner_path(id)?;
        let root = self.workspace_root()?;
        let path = root.join(id);
        if path.parent() != Some(&root)
            || identity(&path)? != fs::read_to_string(owner)?
            || path.canonicalize()? != path
        {
            return Err(invalid("workspace ownership has changed"));
        }
        Ok(path)
    }

    fn check_references(&self, path: &Path, except: Option<&str>) -> io::Result<()> {
        let check = |meta: &SessionMeta| {
            let cwd = Path::new(&meta.cwd);
            if !cwd.is_absolute() {
                return Err(invalid("invalid session directory"));
            }
            // A removed folder can still have an existing symlinked parent.
            // Walk up only for missing components. All other errors block retirement.
            let mut current = cwd;
            let resolved = loop {
                match current.canonicalize() {
                    Ok(folder) => break folder,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        current = current.parent().ok_or(e)?;
                    }
                    Err(e) => return Err(e),
                }
            };
            if cwd.starts_with(path) || resolved.starts_with(path) {
                return Err(io::Error::new(
                    io::ErrorKind::ResourceBusy,
                    "This workspace is still owned by a conversation or Trash entry.",
                ));
            }
            Ok(())
        };
        for meta in self.inner.store.list()? {
            if Some(meta.id.as_str()) != except {
                check(&meta)?;
            }
        }
        // Check the on-disk source too, including a session saved just before
        // a crash between writing its file and updating the index.
        #[derive(Deserialize)]
        struct Header {
            meta: SessionMeta,
        }
        for kind in ["sessions", "trash"] {
            let entries = match fs::read_dir(self.inner.general_dir.join(kind)) {
                Ok(entries) => entries,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            for entry in entries {
                let entry = entry?;
                if entry.file_type()?.is_file() {
                    continue;
                }
                let file = entry.path().join("session.json");
                if !entry.file_type()?.is_dir() || !file.symlink_metadata()?.is_file() {
                    return Err(invalid("invalid session reference"));
                }
                let header: Header =
                    serde_json::from_reader(std::io::BufReader::new(File::open(file)?))?;
                if entry.file_name() != std::ffi::OsStr::new(&header.meta.id) {
                    return Err(invalid("session ID does not match directory"));
                }
                if kind == "sessions" && Some(header.meta.id.as_str()) == except {
                    continue;
                }
                check(&header.meta)?;
            }
        }
        Ok(())
    }

    /// Move an unowned workspace out of circulation. Never recursively remove
    /// a path supplied by a client. The returned directory remains recoverable.
    pub fn cleanup_workspace(&self, id: &str) -> io::Result<PathBuf> {
        let _lock = self.ownership_lock().map_err(io::Error::other)?;
        let path = self.owned_workspace(id)?;
        self.check_references(&path, None)?;
        let archive = self.inner.general_dir.join("retired-workspaces");
        fs::create_dir_all(&archive)?;
        identity(&archive)?;
        let destination = archive.join(id);
        if destination.try_exists()? || self.owned_workspace(id)? != path {
            return Err(invalid("workspace changed during cleanup"));
        }
        fs::rename(path, &destination)?;
        Ok(destination)
    }

    pub async fn promote_workspace(&self, id: &str, destination: &Path) -> io::Result<()> {
        let slot = self.slot(id).await.map_err(io::Error::other)?;
        let mut session = slot.lock().await;
        let _writer = session.begin_update().map_err(io::Error::other)?;
        let _lock = self.ownership_lock().map_err(io::Error::other)?;
        let source = self.owned_workspace(id)?;
        if source != Path::new(&session.stored.meta.cwd) || destination.try_exists()? {
            return Err(invalid("workspace or destination changed"));
        }
        self.check_references(&source, Some(id))?;
        fs::rename(&source, destination)?;
        let target = destination.canonicalize()?;
        self.relocate_locked(&mut session, &target).map_err(|err| {
            io::Error::other(format!("files moved to {}: {err}", target.display()))
        })?;
        // Leave a registered, empty directory for the existing cleanup action.
        fs::create_dir(&source)?;
        self.register_workspace(id, &source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cleanup_requires_ownership_and_readable_references_and_retains_files() {
        let temp = tempfile::tempdir().unwrap();
        let host = GeneralHost::open(temp.path()).unwrap();
        let meta = host.create_workspace_session(None).await.unwrap().meta;
        let dir = Path::new(&meta.cwd);
        let root = dir.parent().unwrap();
        fs::create_dir(root.join("other")).unwrap();
        fs::write(dir.join("keep"), b"content").unwrap();
        for id in [".", "..", "", "other", "a/b", &meta.id] {
            assert!(host.cleanup_workspace(id).is_err());
        }
        let nested = dir.join("nested");
        fs::create_dir(&nested).unwrap();
        let child = host.create_session(&nested, None).await.unwrap();
        host.delete_session(&meta.id).await.unwrap();
        host.empty_trash().unwrap();
        assert!(host.cleanup_workspace(&meta.id).is_err());
        host.delete_session(&child.meta.id).await.unwrap();
        assert!(host.cleanup_workspace(&meta.id).is_err());
        host.empty_trash().unwrap();
        let trash = host.general_dir().join("trash").join("broken");
        fs::create_dir(&trash).unwrap();
        fs::write(trash.join("session.json"), b"{").unwrap();
        assert!(host.cleanup_workspace(&meta.id).is_err());
        fs::write(
            trash.join("session.json"),
            serde_json::to_vec(&json!({"meta":meta})).unwrap(),
        )
        .unwrap();
        assert!(host.cleanup_workspace(&meta.id).is_err());
        fs::rename(trash, temp.path().join("broken")).unwrap();
        let replaced = root.join("original");
        fs::rename(dir, &replaced).unwrap();
        std::os::unix::fs::symlink(&replaced, dir).unwrap();
        assert!(host.cleanup_workspace(&meta.id).is_err());
        fs::rename(dir, root.join("link")).unwrap();
        fs::rename(replaced, dir).unwrap();
        let retired = host.cleanup_workspace(&meta.id).unwrap();
        assert_eq!(fs::read(retired.join("keep")).unwrap(), b"content");
        assert!(root.is_dir());
        assert!(!dir.exists());
    }
}
