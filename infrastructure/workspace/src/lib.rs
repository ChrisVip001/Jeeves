//! Filesystem evidence, path confinement and home-directory files (spills, traces, the size cap)
//! shared by workspace readers and writers.
mod paths;
pub mod quota;
pub mod spill;
#[cfg(test)]
mod spill_tests;
pub mod trace;
use anyhow::{Result, ensure};
pub use paths::inside_workspace;
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMeasurement {
    pub path: String,
    pub bytes: i64,
    pub sha256: String,
}
impl FileMeasurement {
    pub fn from_bytes(path: &Path, bytes: &[u8]) -> Self {
        Self {
            path: path.display().to_string(),
            bytes: bytes.len() as i64,
            sha256: format!("{:x}", Sha256::digest(bytes)),
        }
    }
    pub fn read_text(path: &Path) -> Result<(String, Self)> {
        Self::read_text_limited(path, u64::MAX)
    }
    pub fn read_text_limited(path: &Path, max_bytes: u64) -> Result<(String, Self)> {
        ensure!(
            std::fs::metadata(path)?.is_file(),
            "Verification target is not a regular file"
        );
        let file = std::fs::File::open(path)?;
        let before = file.metadata()?;
        ensure!(
            before.is_file(),
            "Verification target is not a regular file"
        );
        ensure!(
            before.len() <= max_bytes,
            "Verification target exceeds the byte limit"
        );
        let mut text = String::new();
        (&file)
            .take(before.len().saturating_add(1))
            .read_to_string(&mut text)?;
        let after = file.metadata()?;
        ensure!(
            text.len() as u64 == before.len()
                && before.len() == after.len()
                && before.modified()? == after.modified()?,
            "File changed while verification was reading it"
        );
        let measurement = Self::from_bytes(path, text.as_bytes());
        Ok((text, measurement))
    }
    /// Stream regular files, bounded by their original length; concurrent edits fail closed.
    pub fn read(path: &Path) -> Result<Self> {
        let file = std::fs::File::open(path)?;
        let before = file.metadata()?;
        ensure!(
            before.is_file(),
            "Verification target is not a regular file"
        );
        let mut reader = (&file).take(before.len().saturating_add(1));
        let mut hash = Sha256::new();
        let mut buffer = [0_u8; 65_536];
        let mut bytes = 0_u64;
        loop {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            bytes = bytes.saturating_add(count as u64);
            hash.update(&buffer[..count]);
        }
        let after = file.metadata()?;
        ensure!(
            bytes == before.len()
                && before.len() == after.len()
                && before.modified()? == after.modified()?,
            "File changed while verification was reading it"
        );
        ensure!(bytes <= i64::MAX as u64, "File is too large to record");
        Ok(Self {
            path: path.display().to_string(),
            bytes: bytes as i64,
            sha256: format!("{:x}", hash.finalize()),
        })
    }
}
