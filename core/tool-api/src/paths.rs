//! How a tool argument path becomes a filesystem path: `~` expansion, then the turn's cwd.
use std::path::PathBuf;

/// The base for resolving relative paths (session-level working-directory semantics):
/// this turn's working directory first; if unset, keep the status quo (process cwd). Absolute paths pass through.
pub fn resolve_against_cwd(ctx: &crate::ToolCtx, path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        return path;
    }
    match &ctx.cwd {
        Some(base) => base.join(path),
        None => path,
    }
}

/// `~` expansion: models often write `~/docs/x.md`; unexpanded it's a misleading "not found".
/// Only `HOME` / `USERPROFILE` are honored; no dependencies.
pub fn expand_tilde(path: &str) -> PathBuf {
    let home = || {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
    };
    if path == "~"
        && let Some(home) = home()
    {
        return home;
    }
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\"))
        && let Some(home) = home()
    {
        return home.join(rest);
    }
    PathBuf::from(path)
}
