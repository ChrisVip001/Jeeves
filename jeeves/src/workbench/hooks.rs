//! Lifecycle hooks for General: `on_session_start`, `pre_bash`, `post_bash`
//! and `post_turn` shell commands from `$JEEVES_HOME/general/hooks.json`.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Hooks {
    #[serde(default)]
    pub on_session_start: String,
    #[serde(default)]
    pub pre_bash: String,
    #[serde(default)]
    pub post_bash: String,
    #[serde(default)]
    pub post_turn: String,
}

pub fn load(directory: &Path) -> Hooks {
    std::fs::read_to_string(directory.join("hooks.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Hooks>(&text).ok())
        .unwrap_or_default()
}

/// Run one hook with the event JSON on stdin and `JEEVES_HOOK` naming the phase.
/// Returns (success, combined stdout/stderr). A non-zero exit is reported to
/// the caller; pre_bash blocks the command, other phases are observational.
pub async fn run(
    command: &str,
    phase: &str,
    event: &Value,
    cwd: &Path,
) -> Result<(bool, String), String> {
    let mut process = crate::workbench::shell::command(cwd, command).await;
    process.env("JEEVES_HOOK", phase);
    let (code, text) =
        crate::workbench::shell::tail(process, Some(event.to_string().as_bytes()), 30)
            .await
            .map_err(|e| format!("{phase} hook failed: {e}"))?;
    Ok((code == Some(0), text))
}

pub fn event(phase: &str, value: Value) -> Value {
    let mut object = serde_json::Map::new();
    object.insert("phase".into(), Value::String(phase.to_owned()));
    if let Value::Object(fields) = value {
        object.extend(fields);
    }
    Value::Object(object)
}
