//! Small durable preferences owned by the General host: web/TUI settings and
//! project sidebar state (pinned, hidden, trusted). Kept as JSON files so the
//! CLI, the web page and the desktop shell share one source of truth.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "default_theme")]
    pub web_theme: String,
    #[serde(default = "default_thinking")]
    pub show_thinking: String,
    #[serde(default = "default_notify")]
    pub notify: String,
    #[serde(default = "default_true")]
    pub progress_updates: bool,
    #[serde(default)]
    pub confirm_all: bool,
    // Older files wrote next_question=true on unrelated saves. A fresh
    // explicit opt-in is required before a new conversation can incur cost.
    #[serde(default, rename = "next_question_opt_in")]
    pub next_question: bool,
}

fn default_theme() -> String {
    "system".to_owned()
}
fn default_thinking() -> String {
    "titles".to_owned()
}
fn default_notify() -> String {
    "system".to_owned()
}
fn default_true() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            web_theme: default_theme(),
            show_thinking: default_thinking(),
            notify: default_notify(),
            progress_updates: true,
            confirm_all: false,
            next_question: false,
        }
    }
}

impl Settings {
    pub fn value(&self) -> Value {
        json!({
            "web_theme": self.web_theme,
            "show_thinking": self.show_thinking,
            "notify": self.notify,
            "progress_updates": self.progress_updates,
            "confirm_all": self.confirm_all,
            "next_question": self.next_question,
        })
    }
}

/// Content digests captured when the user trusts a project folder. Only files
/// whose bytes still match an entry are loaded as trusted project context.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TrustedProject {
    #[serde(default)]
    pub files: BTreeMap<String, String>,
}

/// One project folder's trust record. Older builds stored a bare boolean; a
/// legacy `true` has no digests and therefore needs a fresh review.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ProjectTrust {
    Decision(bool),
    Files(TrustedProject),
}

/// What the host currently knows about a folder's trust decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectTrustState {
    Trusted,
    Changed,
    Denied,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WorkspacePrefs {
    #[serde(default)]
    pub pinned: Vec<String>,
    #[serde(default)]
    pub hidden: Vec<String>,
    #[serde(default)]
    pub trusted: BTreeMap<String, ProjectTrust>,
    /// Digests of global `$JEEVES_HOME/skills/<name>/SKILL.md` files the user
    /// approved. Changed or new global skills stay out of the catalog until
    /// explicitly trusted again.
    #[serde(default)]
    pub trusted_skills: BTreeMap<String, String>,
}

fn edit<T: Serialize + serde::de::DeserializeOwned + Default, R>(
    path: &Path,
    update: impl FnOnce(&mut T) -> Result<R, String>,
) -> Result<R, String> {
    jeeves_runtime::Store::open(path)
        .and_then(|store| store.update(|value| update(value).map_err(io::Error::other)))
        .map_err(|e| format!("{}: {e}", path.display()))
}

pub fn settings_path(general_dir: &Path) -> std::path::PathBuf {
    general_dir.join("settings.json")
}

pub fn prefs_path(general_dir: &Path) -> std::path::PathBuf {
    general_dir.join("workspace.json")
}

pub fn load_settings(general_dir: &Path) -> Settings {
    jeeves_runtime::Store::load(settings_path(general_dir)).unwrap_or_default()
}

/// Apply one setting from the web API. Unknown keys or invalid values are
/// refused so a bad client cannot wedge every later page load.
pub fn save_setting(
    general_dir: &Path,
    key: &str,
    value: Option<&Value>,
) -> Result<Settings, String> {
    edit(&settings_path(general_dir), |settings: &mut Settings| {
        match key {
            "web_theme" => {
                settings.web_theme = match value.and_then(Value::as_str) {
                    Some("light") => "light".to_owned(),
                    Some("dark") => "dark".to_owned(),
                    Some("system") => "system".to_owned(),
                    None => default_theme(),
                    _ => return Err("web_theme must be system, light or dark".to_owned()),
                };
            }
            "show_thinking" => {
                settings.show_thinking = match value.and_then(Value::as_str) {
                    Some("titles") => "titles".to_owned(),
                    Some("full") => "full".to_owned(),
                    Some("off") => "off".to_owned(),
                    None => default_thinking(),
                    _ => return Err("show_thinking must be titles, full or off".to_owned()),
                };
            }
            "notify" => {
                settings.notify = match value.and_then(Value::as_str) {
                    Some("bell") => "bell".to_owned(),
                    Some("system") => "system".to_owned(),
                    Some("off") => "off".to_owned(),
                    None => default_notify(),
                    _ => return Err("notify must be bell, system or off".to_owned()),
                };
            }
            "progress_updates" | "next_question" | "confirm_all" => {
                let boolean = match value {
                    None => key == "progress_updates",
                    Some(v) => v.as_bool().ok_or("expected a boolean setting")?,
                };
                if key == "confirm_all" {
                    settings.confirm_all = boolean;
                } else if key == "progress_updates" {
                    settings.progress_updates = boolean;
                } else {
                    settings.next_question = boolean;
                }
            }
            _ => return Err(format!("unknown setting {key}")),
        }
        Ok(settings.clone())
    })
}

pub fn load_prefs(general_dir: &Path) -> WorkspacePrefs {
    // Unreadable preferences never grant trust. Writes still return the original error.
    jeeves_runtime::Store::load(prefs_path(general_dir)).unwrap_or_default()
}

pub fn update_prefs(
    general_dir: &Path,
    update: impl FnOnce(&mut WorkspacePrefs),
) -> Result<WorkspacePrefs, String> {
    edit(&prefs_path(general_dir), |prefs: &mut WorkspacePrefs| {
        update(prefs);
        Ok(prefs.clone())
    })
}

pub fn read_value(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or(Value::Null)
}

pub fn write_value(path: &Path, value: &Value) -> Result<(), String> {
    edit(path, |current| {
        *current = value.clone();
        Ok(())
    })
}

pub fn connections_path(general_dir: &Path) -> std::path::PathBuf {
    general_dir.join("connections.json")
}

pub fn workbench_state_path(general_dir: &Path) -> std::path::PathBuf {
    general_dir.join("workbench-state.json")
}

pub fn scripts_path(general_dir: &Path) -> std::path::PathBuf {
    general_dir.join("projects.json")
}

/// Merge sidebar/workbench UI state changes from one client, ignoring stale
/// sequence numbers so two tabs converge on the same values.
pub fn patch_workbench_state(
    general_dir: &Path,
    changes: &Value,
    client: &str,
    seq: u64,
) -> Result<Value, String> {
    let path = workbench_state_path(general_dir);
    edit(&path, |data: &mut Value| {
        if !data.is_object() {
            if !data.is_null() {
                return Err("invalid workbench state".into());
            }
            *data = json!({"values": {}, "clients": {}});
        }
        if !data["values"].is_object() {
            data["values"] = json!({});
        }
        if !data["clients"].is_object() {
            data["clients"] = json!({});
        }
        if let Some(map) = changes.as_object() {
            if map.len() > 200 {
                return Err("Too many UI state changes at once.".to_owned());
            }
            let client = client.chars().take(80).collect::<String>();
            let last = if client.is_empty() {
                0
            } else {
                data["clients"][client.as_str()].as_u64().unwrap_or(0)
            };
            if seq == 0 || seq > last {
                if seq > 0 && !client.is_empty() {
                    data["clients"][client.as_str()] = json!(seq);
                }
                for (key, value) in map {
                    if key.is_empty() || key.len() > 200 {
                        return Err("Invalid UI state key.".to_owned());
                    }
                    if serde_json::to_vec(value).map_or(0, |bytes| bytes.len()) > 100_000 {
                        return Err("A UI state value is too large.".to_owned());
                    }
                    if value.is_null() {
                        if let Some(values) = data["values"].as_object_mut() {
                            values.remove(key);
                        }
                    } else {
                        data["values"][key.as_str()] = value.clone();
                    }
                }
                if let Some(clients) = data["clients"].as_object_mut()
                    && clients.len() > 50
                {
                    let mut rows: Vec<(String, u64)> = clients
                        .iter()
                        .map(|(key, value)| (key.clone(), value.as_u64().unwrap_or(0)))
                        .collect();
                    rows.sort_by_key(|(_, value)| std::cmp::Reverse(*value));
                    clients.clear();
                    for (key, value) in rows.into_iter().take(50) {
                        clients.insert(key, json!(value));
                    }
                }
            }
        }
        Ok(data["values"].clone())
    })
}

pub fn read_workbench_state(general_dir: &Path) -> Value {
    let data = read_value(&workbench_state_path(general_dir));
    if data["values"].is_object() {
        data["values"].clone()
    } else {
        json!({})
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct AllowRulesFile {
    #[serde(default)]
    rules: Vec<String>,
}

pub fn allow_rules_path(general_dir: &Path) -> std::path::PathBuf {
    general_dir.join("approval-rules.json")
}

pub fn load_allow_rules(general_dir: &Path) -> Vec<String> {
    let file: AllowRulesFile =
        jeeves_runtime::Store::load(allow_rules_path(general_dir)).unwrap_or_default();
    file.rules
}

pub fn update_allow_rules(
    general_dir: &Path,
    update: impl FnOnce(&mut Vec<String>) -> Result<(), String>,
) -> Result<Vec<String>, String> {
    edit(
        &allow_rules_path(general_dir),
        |file: &mut AllowRulesFile| {
            update(&mut file.rules)?;
            Ok(file.rules.clone())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_boolean_trust_loads_and_digest_records_round_trip() {
        let legacy: WorkspacePrefs =
            serde_json::from_str(r#"{"trusted":{"/a":true,"/b":false}}"#).unwrap();
        assert!(matches!(legacy.trusted["/a"], ProjectTrust::Decision(true)));
        assert!(matches!(
            legacy.trusted["/b"],
            ProjectTrust::Decision(false)
        ));

        let mut prefs = legacy;
        prefs.trusted.insert(
            "/c".into(),
            ProjectTrust::Files(TrustedProject {
                files: BTreeMap::from([("/c/AGENTS.md".into(), "abc".into())]),
            }),
        );
        let saved = serde_json::to_string(&prefs).unwrap();
        let again: WorkspacePrefs = serde_json::from_str(&saved).unwrap();
        assert!(matches!(again.trusted["/a"], ProjectTrust::Decision(true)));
        let ProjectTrust::Files(record) = &again.trusted["/c"] else {
            panic!("digest record did not round trip");
        };
        assert_eq!(record.files["/c/AGENTS.md"], "abc");
        assert!(again.trusted.contains_key("/b"));
    }
}
