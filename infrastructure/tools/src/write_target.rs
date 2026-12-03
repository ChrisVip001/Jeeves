//! Bind an approved filesystem mutation to its root before waiting for the human.
use crate::roots::{WriteAccess, WriteMount, resolve};
use anyhow::{Context, Result, anyhow, ensure};
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt, OpenOptionsSyncExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use std::{
    ffi::OsStr,
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf},
};

pub(crate) struct WriteTarget {
    root: Dir,
    relative: PathBuf,
    #[cfg(unix)]
    temporary: bool,
}

impl WriteTarget {
    pub(crate) fn bind(path: &Path, mounts: &[WriteMount], unlink: bool) -> Result<Self> {
        ensure!(
            !mounts.is_empty(),
            "No working directory has been chosen yet: select a workspace before writing files."
        );
        let real = if unlink {
            resolve(path.parent().context("Missing parent directory")?)
                .join(path.file_name().context("Missing filename")?)
        } else {
            resolve(path)
        };
        let (mount, relative) = mounts
            .iter()
            .rev()
            .find_map(|mount| real.strip_prefix(&mount.path).ok().map(|p| (mount, p)))
            .filter(|(mount, p)| {
                mount.access != WriteAccess::Protected
                    && !p.as_os_str().is_empty()
                    && p.components().all(|c| matches!(c, Component::Normal(_)))
            })
            .ok_or_else(|| anyhow!("{path:?} is outside the writable scope"))?;
        let root = Dir::open_ambient_dir(&mount.path, ambient_authority())?;
        Ok(Self {
            root,
            relative: relative.into(),
            #[cfg(unix)]
            temporary: mount.access == WriteAccess::Temporary,
        })
    }

    fn parent(&self, create: bool) -> Result<(Dir, &OsStr)> {
        let mut parent = self.root.try_clone()?;
        for component in self.relative.parent().into_iter().flat_map(Path::iter) {
            parent = match parent.open_dir_nofollow(component) {
                Err(e) if create && e.kind() == ErrorKind::NotFound => {
                    match parent.create_dir(component) {
                        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e.into()),
                        _ => {}
                    }
                    parent.open_dir_nofollow(component)?
                }
                result => result?,
            };
        }
        Ok((
            parent,
            self.relative.file_name().context("Missing filename")?,
        ))
    }

    pub(crate) fn write(&self, text: &str) -> Result<()> {
        let (parent, name) = self.parent(true)?;
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create(true)
            .follow(FollowSymlinks::No)
            .nonblock(true);
        #[cfg(unix)]
        if self.temporary {
            cap_std::fs::OpenOptionsExt::mode(&mut options, 0o600);
        }
        let mut file = parent.open_with(name, &options)?;
        let metadata = file.metadata()?;
        ensure!(
            metadata.is_file() && metadata.nlink() == 1,
            "Target must be an unshared regular file"
        );
        file.set_len(0)?;
        file.write_all(text.as_bytes())?;
        Ok(())
    }

    pub(crate) fn remove(&self) -> Result<()> {
        let (parent, name) = self.parent(false)?;
        Ok(parent.remove_file(name)?)
    }
}
