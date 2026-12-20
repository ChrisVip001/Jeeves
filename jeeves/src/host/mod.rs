//! Provider authentication and local process configuration.
pub(crate) mod auth;

use std::io;
use std::path::PathBuf;

pub fn home() -> io::Result<PathBuf> {
    if let Some(value) = std::env::var_os("JEEVES_HOME")
        && !value.is_empty()
    {
        return Ok(PathBuf::from(value));
    }
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".jeeves"))
        .ok_or_else(|| io::Error::other("HOME or JEEVES_HOME is required"))
}

/// Open a local sign-in URL in the system browser. Failure leaves the URL usable.
pub fn open_browser(url: &str) {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(program).arg(url).spawn();
}
