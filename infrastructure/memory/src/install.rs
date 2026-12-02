//! Parse skill indexes, compare versions and publish approved skill text.
//! Each update keeps the prior directory in `.backup` and atomically replaces its SKILL.md.
//! Fetching is injected so local and remote indexes use the same installation path.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::skills::{is_slug, parse_skill_text};

/// One entry of the index. `url` may be http(s) or a local path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    pub name: String,
    pub version: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Installed (`None` = wasn't installed before).
    Installed {
        name: String,
        from: Option<String>,
        to: String,
    },
    /// Already up to date.
    UpToDate { name: String, version: String },
    /// The installed version is newer; left untouched.
    Ahead {
        name: String,
        installed: String,
        offered: String,
    },
    /// Failed; disk untouched.
    Failed { name: String, why: String },
}

impl Outcome {
    /// One human-readable line.
    pub fn line(&self) -> String {
        match self {
            Outcome::Installed { name, from, to } => match from {
                Some(from) => format!("✓ {name}：{from} → {to}"),
                None => format!("✓ {name}: installed {to}"),
            },
            Outcome::UpToDate { name, version } => {
                format!("· {name}: already up to date ({version})")
            }
            Outcome::Ahead {
                name,
                installed,
                offered,
            } => format!(
                "· {name}: local {installed} is newer than the index's {offered}; left alone"
            ),
            Outcome::Failed { name, why } => format!("✗ {name}：{why}"),
        }
    }

    pub fn ok(&self) -> bool {
        !matches!(self, Outcome::Failed { .. })
    }
}

/// Parses the index. Bad entries are skipped with a reason — one broken entry must not fail the update.
pub fn parse_index(text: &str) -> Result<(Vec<IndexEntry>, Vec<String>), String> {
    let parsed: Value =
        serde_json::from_str(text).map_err(|e| format!("the index is not valid JSON: {e}"))?;
    let raw = parsed
        .get("skills")
        .and_then(Value::as_array)
        .ok_or("the index has no skills array")?;

    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    for item in raw {
        let name = item.get("name").and_then(Value::as_str);
        let version = item.get("version").and_then(Value::as_str);
        let url = item.get("url").and_then(Value::as_str);
        match (name, version, url) {
            (Some(name), Some(version), Some(url)) => entries.push(IndexEntry {
                name: name.to_string(),
                version: version.to_string(),
                url: url.to_string(),
            }),
            _ => warnings.push(format!("skipped an entry missing name/version/url: {item}")),
        }
    }
    Ok((entries, warnings))
}

/// Installed `installed`, index offers `offered` — replace or not?
///
/// Pure numeric dotted versions compare segment by segment; non-numeric (`2024-05`)
/// degrades to string comparison — just enough to keep the "no downgrade" rule.
pub fn needs_update(installed: Option<&str>, offered: &str) -> bool {
    let Some(installed) = installed else {
        return true;
    };
    let installed = installed.trim();
    if installed == offered.trim() {
        return false;
    }
    match (numeric(installed), numeric(offered)) {
        (Some(a), Some(b)) => b > a,
        _ => false,
    }
}

fn numeric(version: &str) -> Option<Vec<u32>> {
    version
        .split('.')
        .map(|part| part.trim().parse::<u32>().ok())
        .collect()
}

/// Replace the approved skill text atomically, retaining resources and a backup.
pub fn install(home: &Path, name: &str, content: &str) -> Result<PathBuf, String> {
    validate_content(name, content)?;
    let _guard = lock(home)?;
    write_locked(home, name, content, true)
}

fn validate_content(name: &str, content: &str) -> Result<(), String> {
    if !is_slug(name) {
        return Err(format!("skill name '{name}' is not a valid slug"));
    }
    let skill = parse_skill_text(content).ok_or(
        "the content is not a valid SKILL.md (frontmatter is missing name or description)",
    )?;
    if skill.name != name {
        return Err(format!(
            "the index calls it '{name}' but the file says '{}' — refusing to install a skill under the wrong name",
            skill.name
        ));
    }

    Ok(())
}

pub(crate) fn lock(home: &Path) -> Result<std::fs::File, String> {
    let root = home.join("skills");
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(".install.lock"))
        .map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    Ok(lock)
}

pub(crate) fn write_locked(
    home: &Path,
    name: &str,
    content: &str,
    replace: bool,
) -> Result<PathBuf, String> {
    use std::io::Write;
    let root = home.join("skills");
    let existing = crate::skills::user_skill_path(&root, name)?;
    if existing.is_some() && !replace {
        return Err(format!("a skill named '{name}' already exists"));
    }
    if existing.is_none()
        && root
            .join(name)
            .join("SKILL.md")
            .try_exists()
            .map_err(|e| e.to_string())?
    {
        return Err(format!(
            "The destination for '{name}' already exists with a different or unreadable declaration"
        ));
    }
    let dest = existing.unwrap_or_else(|| root.join(name).join("SKILL.md"));
    let folder = dest.parent().expect("skill folder");
    if folder.is_symlink() || dest.is_symlink() {
        return Err(format!("cannot write a linked skill: {name}"));
    }
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let mut staged = tempfile::NamedTempFile::new_in(&root).map_err(|e| e.to_string())?;
    staged
        .write_all(content.as_bytes())
        .map_err(|e| e.to_string())?;
    if replace && dest.try_exists().map_err(|e| e.to_string())? {
        let backups = root.join(".backup");
        std::fs::create_dir_all(&backups).map_err(|e| e.to_string())?;
        let backup = tempfile::Builder::new()
            .prefix(&format!("{name}-"))
            .tempdir_in(&backups)
            .map_err(|e| e.to_string())?;
        copy_dir(folder, backup.path()).map_err(|e| format!("backup failed: {e}"))?;
        let _ = backup.keep();
        staged
            .persist(&dest)
            .map_err(|e| format!("replace failed: {e}"))?;
    } else {
        staged
            .persist_noclobber(&dest)
            .map_err(|e| format!("could not create skill '{name}': {e}"))?;
    }
    Ok(dest)
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_symlink() {
            return Err(std::io::Error::other(
                "Cannot back up a linked skill resource",
            ));
        }
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// The locally installed version (reads the SKILL.md frontmatter).
pub fn installed_version(home: &Path, name: &str) -> Option<String> {
    if !is_slug(name) {
        return None;
    }
    let path = crate::skills::user_skill_path(&home.join("skills"), name).ok()??;
    let text = std::fs::read_to_string(path).ok()?;
    parse_skill_text(&text).and_then(|skill| skill.version)
}

/// Updates everything per the index. `fetch` is injected by the caller (HTTP or local
/// file), so this layer knows nothing about the network and tests need none.
pub async fn update_all<F, Fut>(home: &Path, entries: &[IndexEntry], fetch: F) -> Vec<Outcome>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Result<String, String>>,
{
    let mut outcomes = Vec::new();
    for entry in entries {
        let installed = installed_version(home, &entry.name);
        if !needs_update(installed.as_deref(), &entry.version) {
            outcomes.push(match installed {
                Some(version) if version == entry.version => Outcome::UpToDate {
                    name: entry.name.clone(),
                    version,
                },
                Some(installed) => Outcome::Ahead {
                    name: entry.name.clone(),
                    installed,
                    offered: entry.version.clone(),
                },
                None => Outcome::UpToDate {
                    name: entry.name.clone(),
                    version: entry.version.clone(),
                },
            });
            continue;
        }

        let content = match fetch(entry.url.clone()).await {
            Ok(content) => content,
            Err(why) => {
                outcomes.push(Outcome::Failed {
                    name: entry.name.clone(),
                    why: format!("fetch failed: {why}"),
                });
                continue;
            }
        };
        let update = || {
            validate_content(&entry.name, &content)?;
            let offered = parse_skill_text(&content).and_then(|skill| skill.version);
            if offered
                .as_deref()
                .is_some_and(|version| version != entry.version)
            {
                return Err(format!(
                    "The index version for '{}' differs from the downloaded version",
                    entry.name
                ));
            }
            let _guard = lock(home)?;
            if installed_version(home, &entry.name) != installed {
                return Err(format!(
                    "Skill '{}' changed during download; retry the update",
                    entry.name
                ));
            }
            write_locked(home, &entry.name, &content, true)
        };
        match update() {
            Ok(_) => outcomes.push(Outcome::Installed {
                name: entry.name.clone(),
                from: installed,
                to: entry.version.clone(),
            }),
            Err(why) => outcomes.push(Outcome::Failed {
                name: entry.name.clone(),
                why,
            }),
        }
    }
    outcomes
}
