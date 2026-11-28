//! A local file receiver for an immutable payload referenced by digest.
use anyhow::{Context, Result, ensure};
use jeeves_engine::workflow::{Inbox, Operation, Receipt, digest};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf},
};

pub struct FileInbox<'a> {
    dir: &'a Path,
    path: PathBuf,
    identity: &'a str,
    name: &'a str,
    bytes: &'a str,
    pub content_digest: String,
}

impl<'a> FileInbox<'a> {
    pub fn new(dir: &'a Path, identity: &'a str, name: &'a str, bytes: &'a str) -> Result<Self> {
        ensure!(
            matches!(
                Path::new(name).components().next(),
                Some(Component::Normal(_))
            ) && Path::new(name).file_name() == Some(name.as_ref())
                && !name.contains('\\'),
            "Output must be a file name"
        );
        Ok(Self {
            dir,
            path: dir.join(name),
            identity,
            name,
            bytes,
            content_digest: digest(&[bytes]),
        })
    }

    fn check(&self, op: &Operation) -> Result<()> {
        ensure!(
            op.inbox == self.identity
                && op.destination == self.name
                && op.body == self.content_digest,
            "File delivery differs from the committed destination or content"
        );
        Ok(())
    }

    /// Check the frozen grant and destination before dispatch can become uncertain.
    pub fn preflight(&self, op: &Operation) -> Result<()> {
        self.check(op)?;
        self.exists()?;
        Ok(())
    }

    fn exists(&self) -> Result<bool> {
        match fs::symlink_metadata(self.dir) {
            Ok(meta) => ensure!(meta.is_dir(), "Output directory is not a regular directory"),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        }
        match fs::symlink_metadata(&self.path) {
            Ok(meta) => ensure!(
                meta.is_file() && meta.len() == self.bytes.len() as u64,
                "Existing output differs; retained for review"
            ),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        }
        ensure!(
            fs::read(&self.path)? == self.bytes.as_bytes(),
            "Existing output differs; retained for review"
        );
        fs::File::open(&self.path)?.sync_all()?;
        #[cfg(unix)]
        fs::File::open(self.dir)?.sync_all()?;
        Ok(true)
    }
}

impl Inbox for FileInbox<'_> {
    async fn publish(&self, op: &Operation) -> Result<()> {
        self.check(op)?;
        if self.exists()? {
            return Ok(());
        }
        fs::create_dir_all(self.dir)?;
        ensure!(
            fs::symlink_metadata(self.dir)?.is_dir(),
            "Invalid output directory"
        );
        let mut file = tempfile::NamedTempFile::new_in(self.dir)?;
        file.write_all(self.bytes.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist_noclobber(&self.path)
            .context("publishing immutable file")?;
        #[cfg(unix)]
        fs::File::open(self.dir)?.sync_all()?;
        Ok(())
    }

    async fn receipt(&self, op: &Operation) -> Result<Option<Receipt>> {
        self.check(op)?;
        ensure!(
            self.exists()?,
            "Dispatched file is missing. Reconcile the collected output before acknowledging delivery"
        );
        Ok(Some(Receipt {
            id: digest(&["file-receipt-v1", &op.id, &self.content_digest]),
            operation: op.id.clone(),
            digest: op.digest(),
        }))
    }
}
