use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Error, ErrorKind, Write},
    marker::PhantomData,
    path::{Path, PathBuf},
};

/// A small non-null JSON document in a trusted private directory on a local filesystem.
/// All participants must cooperate. Keep both the document and its sibling lock.
/// Transactions are synchronous and must never re-enter the same store.
pub struct Store<T> {
    path: PathBuf,
    _type: PhantomData<T>,
}

impl<T: Serialize + DeserializeOwned + Default> Store<T> {
    /// A crashed process drops this fence. Never block an async worker waiting on another dispatch.
    pub(crate) fn dispatch_fence(&self) -> io::Result<File> {
        let path = self.path.with_added_extension("dispatch.lock");
        check_file(&path)?;
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        file.try_lock()?;
        Ok(file)
    }
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let store = Self::at(path)?;
        store.read()?;
        Ok(store)
    }

    /// Read once with the same lock and lost-document checks as a long-lived store.
    pub fn load(path: impl AsRef<Path>) -> io::Result<T> {
        Self::at(path)?.read()
    }

    fn at(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        if path.file_name().is_none()
            || path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lock"))
        {
            return Err(Error::new(ErrorKind::InvalidInput, "invalid state path"));
        }
        let parent = path.parent().unwrap();
        let mut dirs = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
        dirs.recursive(true).create(parent)?;
        Ok(Self {
            path,
            _type: PhantomData,
        })
    }

    fn lock(&self) -> io::Result<File> {
        let path = self.path.with_added_extension("lock");
        check_file(&path)?;
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let lock = options
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        lock.lock()?;
        check_file(&self.path)?;
        Ok(lock)
    }

    fn lock_and_read(&self) -> io::Result<(File, T)> {
        let lock = self.lock()?;
        let data = match fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice::<Option<T>>(&bytes)
                .map_err(|e| Error::new(ErrorKind::InvalidData, e))?
                .ok_or_else(|| Error::new(ErrorKind::InvalidData, "empty state"))?,
            Err(e) if e.kind() == ErrorKind::NotFound && lock.metadata()?.len() == 0 => {
                T::default()
            }
            Err(e) => return Err(e),
        };
        Ok((lock, data))
    }

    pub fn read(&self) -> io::Result<T> {
        self.lock_and_read().map(|(_, data)| data)
    }

    /// Keep the lock across a bounded authorization check and read.
    pub fn inspect<R>(&self, f: impl FnOnce(&T) -> io::Result<R>) -> io::Result<R> {
        let (_lock, data) = self.lock_and_read()?;
        f(&data)
    }

    /// An error in the callback never commits the in-memory mutation.
    /// An I/O error after rename requires reading back before taking further action.
    pub fn update<R>(&self, f: impl FnOnce(&mut T) -> io::Result<R>) -> io::Result<R> {
        let (mut lock, mut data) = self.lock_and_read()?;
        let result = f(&mut data)?;
        self.publish(&mut lock, &data)?;
        Ok(result)
    }

    /// Only for an explicit repair request. Never reset valid, missing or
    /// unreadable state. A failed backup leaves the original untouched.
    pub fn repair_invalid(path: impl AsRef<Path>) -> io::Result<PathBuf> {
        let store = Self::at(path)?;
        let mut lock = store.lock()?;
        let original = fs::read(&store.path)?;
        if let Ok(Some(_)) = serde_json::from_slice::<Option<T>>(&original) {
            return Err(Error::new(ErrorKind::InvalidInput, "state is valid"));
        }
        let parent = store.path.parent().unwrap();
        let name = store.path.file_stem().unwrap().to_string_lossy();
        let mut backup = tempfile::Builder::new()
            .prefix(&format!("{name}.recovery-"))
            .suffix(".json")
            .tempfile_in(parent)?;
        backup.write_all(&original)?;
        backup.as_file().sync_all()?;
        let (_, saved) = backup.keep().map_err(|e| e.error)?;
        #[cfg(unix)]
        File::open(parent)?.sync_all()?;
        store.publish(&mut lock, &T::default())?;
        Ok(saved)
    }

    fn publish(&self, lock: &mut File, data: &T) -> io::Result<()> {
        let parent = self.path.parent().unwrap();
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        let bytes = serde_json::to_vec(data)?;
        if bytes == b"null" {
            return Err(Error::new(ErrorKind::InvalidData, "empty state"));
        }
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        if lock.metadata()?.len() == 0 {
            lock.write_all(b"1")?;
            lock.sync_all()?;
        }
        tmp.persist(&self.path).map_err(|e| e.error)?;
        #[cfg(unix)]
        File::open(parent)?.sync_all()?;
        Ok(())
    }
}

fn check_file(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => Ok(()),
        Ok(_) => Err(Error::new(ErrorKind::InvalidInput, "expected regular file")),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_update_bad_data_and_lost_state_never_reinitialize() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("state.json");
        let store = Store::<Vec<u64>>::open(&path)?;
        store.update(|state| {
            state.push(1);
            Ok(())
        })?;
        let rejected: io::Result<()> = store.update(|state| {
            state.push(2);
            Err(ErrorKind::PermissionDenied.into())
        });
        assert!(rejected.is_err());
        assert_eq!(store.read()?, vec![1]);
        fs::rename(&path, dir.path().join("backup"))?;
        assert!(store.read().is_err());
        assert!(Store::<Vec<u64>>::open(&path).is_err());
        assert_eq!(
            Store::<Vec<u64>>::load(&path).unwrap_err().kind(),
            ErrorKind::NotFound
        );
        fs::write(&path, b"bad")?;
        assert!(store.update(|_| Ok(())).is_err());
        assert_eq!(
            Store::<Vec<u64>>::load(&path).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(fs::read(&path)?, b"bad");
        let saved = Store::<Vec<u64>>::repair_invalid(&path)?;
        assert_eq!(fs::read(saved)?, b"bad");
        assert!(store.read()?.is_empty());
        assert!(Store::<Vec<u64>>::repair_invalid(&path).is_err());
        Ok(())
    }
}
