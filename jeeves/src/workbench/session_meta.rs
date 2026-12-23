//! Session metadata index owned by the General product, persisted through the shared runtime store.
use jeeves_runtime::Store;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ShellMode {
    #[default]
    Native,
    Isolated,
    Container,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SessionMeta {
    #[serde(default)]
    pub shell: ShellMode,
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_id: Option<String>,
    pub cwd: String,
    pub provider: String,
    pub model: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub model_calls: u64,
    pub input_tokens: u64,
    #[serde(default)]
    pub cached_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub cost_known: bool,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub worktree: Option<WorktreeMeta>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeMeta {
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub base: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    sessions: BTreeMap<String, SessionMeta>,
}

pub struct SessionStore(Store<Index>);

impl SessionStore {
    pub fn open(directory: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(directory)?;
        Ok(Self(Store::open(directory.join("session-index.json"))?))
    }

    pub fn upsert(&self, meta: &SessionMeta) -> io::Result<()> {
        if meta.id.trim().is_empty() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.0.update(|index| {
            index.sessions.insert(meta.id.clone(), meta.clone());
            Ok(())
        })
    }

    pub fn remove(&self, id: &str) -> io::Result<()> {
        self.0.update(|index| {
            index.sessions.remove(id);
            Ok(())
        })
    }

    pub fn get(&self, id: &str) -> io::Result<Option<SessionMeta>> {
        self.0.inspect(|index| Ok(index.sessions.get(id).cloned()))
    }

    pub fn list(&self) -> io::Result<Vec<SessionMeta>> {
        self.0.inspect(|index| {
            let mut items: Vec<SessionMeta> = index.sessions.values().cloned().collect();
            items.sort_by_key(|item| std::cmp::Reverse(item.updated_at));
            Ok(items)
        })
    }
}
