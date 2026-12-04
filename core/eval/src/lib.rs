//! Shared case formats, replay contracts, model grading and persisted evaluation reports.
use std::path::Path;
pub mod jsonl;
pub mod judge;
pub mod replay;
pub mod report;
pub mod scenario;

/// `{{home}}` in cases always expands to a **forward-slash** path.
///
/// Fixture files often embed it inside JSON (mcp.json args, tool arguments), while a
/// Windows home looks like `C:\Users\…\Temp\.tmp42`: backslashes are illegal JSON
/// escapes, so the fixture would be judged "not valid JSON" and the case fails on its
/// own fixture. Forward slashes are legal separators in the Windows file API — both read.
pub fn expand_home(text: &str, home: &Path) -> String {
    text.replace("{{home}}", &home.display().to_string().replace('\\', "/"))
}
