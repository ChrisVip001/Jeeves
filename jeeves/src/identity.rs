//! One identity for every Jeeves channel. The host supplies the authenticated
//! owner; clients never grant authority by naming an account.
use std::{
    fs::File,
    io::{self, Read},
};

pub(crate) fn random_token() -> io::Result<String> {
    let mut bytes = [0u8; 24];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The local OS user owns the private data directory. Never accept identity from CLI arguments.
pub const LOCAL_OWNER: &str = "local-owner";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Principal {
    owner: String,
}

impl Principal {
    pub fn new(owner: &str) -> io::Result<Self> {
        if owner.trim().is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty owner"));
        }
        Ok(Self {
            owner: owner.into(),
        })
    }

    pub fn local() -> Self {
        Self {
            owner: LOCAL_OWNER.into(),
        }
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }
}

pub(crate) fn validate_id(value: &str) -> io::Result<()> {
    if !(1..=96).contains(&value.len())
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Invalid ID."));
    }
    Ok(())
}
