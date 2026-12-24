use super::*;
use crate::workbench::state::{ProjectTrust, ProjectTrustState, TrustedProject};
use contract::{PromptSections, TurnInstructions};

use sha2::{Digest, Sha256};
use std::{fmt::Write as _, io::Read};

/// Folders never scanned when recording a trust decision. Project context
/// lives at the project root and in `.jeeves` / `.agents`, never in these.
const TRUST_SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    "coverage",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    ".turbo",
    "out",
];
const TRUST_SCAN_DIRS: usize = 4096;
const TRUST_SCAN_ENTRIES: usize = 50_000;
const TRUST_FILES_MAX: usize = 256;
const TRUST_FILE_BYTES_MAX: u64 = 8 * 1024 * 1024;

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Whether a project-relative path is a file whose contents can enter the
/// model's trusted instructions: an instruction file, a skill or a command.
fn eligible_trust_file(rel: &Path) -> bool {
    let Some(name) = rel.file_name().and_then(|value| value.to_str()) else {
        return false;
    };
    if name == "AGENTS.md" || name == "AGENTS.override.md" {
        return true;
    }
    let parts: Vec<String> = rel
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    let count = parts.len();
    let under_dotdir = |index: usize| matches!(parts[index].as_str(), ".jeeves" | ".agents");
    if count >= 4
        && name == "SKILL.md"
        && parts[count - 3] == "skills"
        && !parts[count - 2].is_empty()
        && under_dotdir(count - 4)
    {
        return true;
    }
    count >= 3 && name.ends_with(".md") && parts[count - 2] == "commands" && under_dotdir(count - 3)
}

/// Hash every instruction, skill and command file currently under `root`.
fn trusted_surface(root: &Path) -> Result<TrustedProject, String> {
    let mut files = BTreeMap::new();
    let mut pending = vec![(root.to_path_buf(), PathBuf::new())];
    let mut visited_dirs = 0usize;
    let mut seen_entries = 0usize;
    while let Some((dir, rel)) = pending.pop() {
        visited_dirs += 1;
        if visited_dirs > TRUST_SCAN_DIRS {
            return Err(
                "Project has too many folders to scan for trust; trust a narrower folder.".into(),
            );
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen_entries += 1;
            if seen_entries > TRUST_SCAN_ENTRIES {
                return Err(
                    "Project has too many files to scan for trust; trust a narrower folder.".into(),
                );
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name();
            let child = rel.join(&name);
            if kind.is_dir() {
                if !TRUST_SKIP_DIRS.iter().any(|skip| name == *skip) {
                    pending.push((entry.path(), child));
                }
                continue;
            }
            if !eligible_trust_file(&child) {
                continue;
            }
            let Ok(file) = entry.path().canonicalize() else {
                continue;
            };
            if !file.starts_with(root) || !file.is_file() {
                continue;
            }
            if std::fs::metadata(&file).is_ok_and(|meta| meta.len() > TRUST_FILE_BYTES_MAX) {
                return Err(format!("{} is too large to trust.", child.display()));
            }
            let Ok(bytes) = std::fs::read(&file) else {
                return Err(format!(
                    "{} could not be read while trusting the project.",
                    child.display()
                ));
            };
            let Some(key) = file.to_str().map(str::to_owned) else {
                continue;
            };
            files.insert(key, sha256_hex(&bytes));
            if files.len() > TRUST_FILES_MAX {
                return Err(
                    "Project has too many instruction, skill or command files to trust; trust a narrower folder."
                        .into(),
                );
            }
        }
    }
    Ok(TrustedProject { files })
}

/// A file inside `root` that exists and could be read as project context.
fn project_candidate(root: &Path, path: &Path) -> Option<PathBuf> {
    let file = path.canonicalize().ok()?;
    (file.starts_with(root) && file.is_file()).then_some(file)
}

fn approved_bytes(
    root: &Path,
    approved: &BTreeMap<String, String>,
    path: &Path,
) -> Option<Vec<u8>> {
    let file = project_candidate(root, path)?;
    let expected = approved.get(file.to_str()?)?;
    let bytes = std::fs::read(&file).ok()?;
    (sha256_hex(&bytes) == *expected).then_some(bytes)
}

fn approved_text(root: &Path, approved: &BTreeMap<String, String>, path: &Path) -> Option<String> {
    String::from_utf8(approved_bytes(root, approved, path)?).ok()
}

/// Every file that could enter trusted context for `cwd` under `root`. An
/// existing candidate missing from the approved digests is a changed project.
fn context_candidates(cwd: &Path, root: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let Ok(cwd) = cwd.canonicalize() else {
        return paths;
    };
    let mut ancestors: Vec<&Path> = cwd
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .collect();
    ancestors.reverse();
    for dir in ancestors {
        for name in ["AGENTS.override.md", "AGENTS.md"] {
            let path = dir.join(name);
            if project_candidate(root, &path).is_some() {
                paths.push(path);
                break;
            }
        }
    }
    for (_name, path) in GeneralHost::project_skill_paths(&cwd) {
        paths.push(path);
    }
    for dir in [
        cwd.join(".jeeves").join("commands"),
        cwd.join(".agents").join("commands"),
    ] {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if entry.path().is_file()
                    && entry.path().extension().and_then(|ext| ext.to_str()) == Some("md")
                {
                    paths.push(entry.path());
                }
            }
        }
    }
    paths
}

fn skill_paths(root: &Path, dirs: &[&str]) -> BTreeMap<String, PathBuf> {
    let mut paths = BTreeMap::new();
    let Ok(root) = root.canonicalize() else {
        return paths;
    };
    for subdir in dirs {
        let dir = root.join(subdir);
        if !dir.canonicalize().is_ok_and(|path| path == dir) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let file = entry.path().join("SKILL.md");
            if !name.chars().any(char::is_control)
                && entry.file_type().is_ok_and(|t| t.is_dir())
                && file.symlink_metadata().is_ok_and(|m| m.is_file())
            {
                paths.entry(name).or_insert(file);
            }
        }
    }
    paths
}

// One declaration, never a prefix of instructions. Complex YAML falls
// back to a Markdown title or the directory name. No YAML parser needed.
fn description(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(8192)
        .read_to_end(&mut bytes)
        .ok()?;
    description_text(&String::from_utf8_lossy(&bytes))
}

fn description_text(text: &str) -> Option<String> {
    let mut lines = text.lines().peekable();
    if lines.peek().is_some_and(|l| l.trim() == "---") {
        lines.next();
        for line in lines.by_ref().take_while(|l| l.trim() != "---") {
            if let Some(value) = line.strip_prefix("description:") {
                let value = value.trim().trim_matches(['\'', '"']);
                if !value.is_empty() && !value.starts_with(['|', '>']) {
                    return Some(value.chars().take(200).collect());
                }
            }
        }
    }
    lines
        .find(|line| line.starts_with("# "))
        .map(|line| line.chars().take(200).collect())
}

/// The skill catalog keeps every name and path within a fixed character
/// budget. Descriptions share whatever room is left after those lines, and
/// are shortened evenly instead of dropping skills from the tail.
const SKILL_CATALOG_CHARS: usize = 6_000;

fn skill_catalog(skills: BTreeMap<String, (PathBuf, Option<String>)>) -> String {
    const HEADER: &str = "Read SKILL.md when relevant:";
    let entries: Vec<(String, PathBuf, Option<String>)> = skills
        .into_iter()
        .map(|(name, (path, summary))| (name, path, summary))
        .collect();
    let base = HEADER.chars().count()
        + entries
            .iter()
            .map(|(name, path, _)| format!("\n- {name} ({})", path.display()).chars().count())
            .sum::<usize>();
    let described = base
        + entries
            .iter()
            .map(|(_, _, summary)| {
                summary
                    .as_deref()
                    .map_or(0, |text| format!(" — {text}").chars().count())
            })
            .sum::<usize>();
    let mut catalog = String::from(HEADER);
    if described <= SKILL_CATALOG_CHARS {
        for (name, path, summary) in entries {
            let summary = summary.map(|s| format!(" — {s}")).unwrap_or_default();
            write!(catalog, "\n- {name}{summary} ({})", path.display())
                .expect("writing to String cannot fail");
        }
        return catalog;
    }
    const NOTICE: &str = "\nSome skill descriptions were shortened to fit the context budget; read SKILL.md for details.";
    let available = SKILL_CATALOG_CHARS.saturating_sub(base + NOTICE.chars().count());
    let per = available / entries.len().max(1);
    let mut shortened = false;
    for (name, path, summary) in entries {
        let text = match summary {
            Some(summary) => {
                let full = format!(" — {summary}");
                if full.chars().count() <= per {
                    full
                } else {
                    shortened = true;
                    if per >= 8 {
                        let mut clipped: String = summary.chars().take(per - 4).collect();
                        clipped.push('…');
                        format!(" — {clipped}")
                    } else {
                        String::new()
                    }
                }
            }
            None => String::new(),
        };
        write!(catalog, "\n- {name}{text} ({})", path.display())
            .expect("writing to String cannot fail");
    }
    if shortened {
        catalog.push_str(NOTICE);
    }
    catalog
}

impl GeneralHost {
    pub fn project_skill_paths(cwd: &Path) -> BTreeMap<String, PathBuf> {
        skill_paths(cwd, &[".jeeves/skills", ".agents/skills"])
    }

    pub fn global_skill_paths(&self) -> BTreeMap<String, PathBuf> {
        skill_paths(&self.inner.home, &["skills"])
    }

    fn global_skill_key(&self, path: &Path) -> Option<String> {
        let file = path.canonicalize().ok()?;
        let root = self.inner.home.canonicalize().ok()?.join("skills");
        if !file.starts_with(&root) || !file.is_file() {
            return None;
        }
        Some(file.to_str()?.to_owned())
    }

    fn global_skill_digest(&self, path: &Path) -> Option<(String, String)> {
        let key = self.global_skill_key(path)?;
        let meta = std::fs::metadata(&key).ok()?;
        if meta.len() > 1_000_000 {
            return None;
        }
        let bytes = std::fs::read(&key).ok()?;
        Some((key, sha256_hex(&bytes)))
    }

    /// A global skill is loaded into model instructions only while its bytes
    /// match the digest the user last approved.
    pub fn global_skill_trusted(&self, path: &Path) -> bool {
        let Some((key, digest)) = self.global_skill_digest(path) else {
            return false;
        };
        self.workspace_prefs()
            .trusted_skills
            .get(&key)
            .is_some_and(|stored| stored == &digest)
    }

    pub fn trust_global_skill_path(&self, path: &Path) -> Result<(), String> {
        let (key, digest) = self
            .global_skill_digest(path)
            .ok_or("Only regular skills under the Jeeves skills folder can be trusted.")?;
        self.update_workspace_prefs(|prefs| {
            prefs.trusted_skills.insert(key, digest);
        })
        .map(|_| ())
    }

    pub fn distrust_global_skill_path(&self, path: &Path) {
        let Some(key) = self.global_skill_key(path) else {
            return;
        };
        let _ = self.update_workspace_prefs(|prefs| {
            prefs.trusted_skills.remove(&key);
        });
    }

    pub fn trust_global_skill(&self, name: &str) -> Result<(), String> {
        let Some(path) = self.global_skill_paths().get(name).cloned() else {
            return Err(format!("No global skill named {name}."));
        };
        self.trust_global_skill_path(&path)
    }

    pub fn distrust_global_skill(&self, name: &str) -> Result<(), String> {
        let Some(path) = self.global_skill_paths().get(name).cloned() else {
            return Err(format!("No global skill named {name}."));
        };
        self.distrust_global_skill_path(&path);
        Ok(())
    }

    pub(super) fn turn_instructions(
        &self,
        cwd: &Path,
        shell: ShellMode,
        progress_updates: bool,
    ) -> TurnInstructions {
        let mut workspace = PromptSections::default();
        let scope = self.project_scope(cwd);
        if let Some((root, ProjectTrust::Files(record))) = &scope
            && let Some(project) = project_instructions(cwd, root, shell, &record.files)
        {
            workspace.set("project", project);
        }
        let mut skills: BTreeMap<String, (PathBuf, Option<String>)> = BTreeMap::new();
        if shell == ShellMode::Native {
            for (name, path) in self.global_skill_paths() {
                if !self.global_skill_trusted(&path) {
                    continue;
                }
                let summary = description(&path);
                skills.insert(name, (path, summary));
            }
        }
        if let Some((root, ProjectTrust::Files(record))) = &scope {
            for (name, path) in Self::project_skill_paths(cwd) {
                let Some(bytes) = approved_bytes(root, &record.files, &path) else {
                    continue;
                };
                let head = &bytes[..bytes.len().min(8192)];
                let summary = description_text(&String::from_utf8_lossy(head));
                skills.insert(name, (path, summary));
            }
        }
        if !skills.is_empty() {
            workspace.set("skills", skill_catalog(skills));
        }
        if shell == ShellMode::Native
            && let Ok(servers) = crate::workbench::mcp::list_servers(&self.inner.general_dir)
            && !servers.is_empty()
        {
            let names: Vec<String> = servers
                .into_iter()
                .filter(|(name, _)| !name.chars().any(char::is_control))
                .map(|(name, _)| format!("`{name}`"))
                .collect();
            if !names.is_empty() {
                workspace.set("mcp", format!(
                    "Configured MCP servers: {}. From bash use `\"$JEEVES_EXECUTABLE\" mcp tools NAME` and `\"$JEEVES_EXECUTABLE\" mcp call NAME TOOL JSON` to inspect or call their tools.",
                    names.join(", ")
                ));
            }
        }

        let mut communication = PromptSections::default();
        communication.set_communication(progress_updates);
        TurnInstructions {
            contract: PromptSections::workbench(shell).render(),
            workspace: workspace.render(),
            communication: communication.render(),
        }
    }

    // The closest explicit choice wins. A child grant does not implicitly
    // authorize instruction files in its parents.
    fn project_scope(&self, cwd: &Path) -> Option<(PathBuf, ProjectTrust)> {
        let prefs = self.workspace_prefs();
        let cwd = cwd.canonicalize().ok()?;
        cwd.ancestors().find_map(|dir| {
            prefs
                .trusted
                .get(dir.to_str()?)
                .map(|entry| (dir.to_owned(), entry.clone()))
        })
    }

    /// Whether the approved project context still matches the files on disk.
    /// `None` means no decision was recorded for this path.
    pub fn project_trust_state(&self, cwd: &Path) -> Option<ProjectTrustState> {
        let (root, entry) = self.project_scope(cwd)?;
        match entry {
            ProjectTrust::Decision(false) => Some(ProjectTrustState::Denied),
            ProjectTrust::Decision(true) => {
                // A legacy boolean predates content digests. Existing context
                // files must be explicitly trusted again before they load.
                let changed = context_candidates(cwd, &root)
                    .iter()
                    .any(|path| project_candidate(&root, path).is_some());
                Some(if changed {
                    ProjectTrustState::Changed
                } else {
                    ProjectTrustState::Trusted
                })
            }
            ProjectTrust::Files(record) => {
                let changed = context_candidates(cwd, &root).iter().any(|path| {
                    project_candidate(&root, path).is_some()
                        && approved_text(&root, &record.files, path).is_none()
                });
                Some(if changed {
                    ProjectTrustState::Changed
                } else {
                    ProjectTrustState::Trusted
                })
            }
        }
    }

    pub fn project_trust(&self, cwd: &Path) -> Option<bool> {
        self.project_trust_state(cwd)
            .map(|state| state == ProjectTrustState::Trusted)
    }

    /// Whether a trust decision applies to at least one context file at `cwd`.
    pub fn project_has_context(&self, cwd: &Path) -> bool {
        let Some((root, _)) = self.project_scope(cwd) else {
            return false;
        };
        context_candidates(cwd, &root)
            .iter()
            .any(|path| project_candidate(&root, path).is_some())
    }

    /// Whether one concrete project file still matches the digests the user approved.
    pub fn project_file_approved(&self, cwd: &Path, path: &Path) -> bool {
        let Some((root, ProjectTrust::Files(record))) = self.project_scope(cwd) else {
            return false;
        };
        approved_bytes(&root, &record.files, path).is_some()
    }

    pub fn set_project_trust(
        &self,
        cwd: &Path,
        trusted: bool,
    ) -> Result<crate::workbench::state::WorkspacePrefs, String> {
        let path = cwd.canonicalize().map_err(|e| e.to_string())?;
        if !path.is_dir() {
            return Err("Choose an existing project folder.".into());
        }
        let key = path.to_str().ok_or("Invalid project path.")?.to_owned();
        let entry = if trusted {
            ProjectTrust::Files(trusted_surface(&path)?)
        } else {
            ProjectTrust::Decision(false)
        };
        self.update_workspace_prefs(|prefs| {
            prefs.trusted.insert(key, entry);
        })
    }

    pub fn expand_command(&self, cwd: &Path, name: &str, args: &str) -> Option<String> {
        let cwd = cwd.canonicalize().ok()?;
        let (_, ProjectTrust::Files(record)) = self.project_scope(&cwd)? else {
            return None;
        };
        expand_custom_command(&cwd, &record.files, name, args)
    }
}

fn project_instructions(
    cwd: &Path,
    trusted_root: &Path,
    shell: ShellMode,
    approved: &BTreeMap<String, String>,
) -> Option<String> {
    let cwd = cwd.canonicalize().ok()?;
    let root = if shell != ShellMode::Native {
        &cwd
    } else {
        trusted_root
    };
    let mut extra = String::new();
    let mut ancestors: Vec<&Path> = cwd
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .collect();
    ancestors.reverse();
    for dir in ancestors {
        for name in ["AGENTS.override.md", "AGENTS.md"] {
            let path = dir.join(name);
            if project_candidate(root, &path).is_none() {
                continue;
            }
            if let Some(text) = approved_text(root, approved, &path)
                && text.chars().count() <= 32_000
            {
                if !extra.is_empty() {
                    extra.push_str("\n\n");
                }
                write!(
                    extra,
                    "Project instructions ({}):\n{}",
                    path.display(),
                    text.trim()
                )
                .expect("writing to String cannot fail");
            }
            break;
        }
    }
    (!extra.is_empty()).then_some(extra)
}

/// Expand a project user command from `.jeeves/commands/<name>.md` or
/// `.agents/commands/<name>.md`; `$ARGUMENTS` is replaced with the command tail.
fn expand_custom_command(
    cwd: &Path,
    approved: &BTreeMap<String, String>,
    name: &str,
    args: &str,
) -> Option<String> {
    if name.is_empty()
        || !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
    {
        return None;
    }
    let candidates = [
        cwd.join(".jeeves")
            .join("commands")
            .join(format!("{name}.md")),
        cwd.join(".agents")
            .join("commands")
            .join(format!("{name}.md")),
    ];
    let text = candidates
        .iter()
        .find_map(|path| approved_text(cwd, approved, path))?;
    let mut body = text.trim().to_owned();
    if body.starts_with("---")
        && let Some(end) = body[3..].find("\n---")
    {
        body = body[3 + end + 4..].trim_start().to_owned();
    }
    let has_placeholder = body.contains("$ARGUMENTS") || body.contains("${ARGUMENTS}");
    let expanded = body
        .replace("${ARGUMENTS}", args)
        .replace("$ARGUMENTS", args);
    Some(if !has_placeholder && !args.trim().is_empty() {
        format!("{expanded}\n\n{args}")
    } else {
        expanded
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn mcp_catalog_uses_current_executable() {
        let temp = tempfile::tempdir().unwrap();
        let host = GeneralHost::open(temp.path()).unwrap();
        host.mcp_add(
            "demo",
            McpServer {
                command: Some("python3".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let instructions = host.turn_instructions(temp.path(), ShellMode::Native, true);
        assert!(
            instructions
                .workspace
                .contains("`\"$JEEVES_EXECUTABLE\" mcp tools NAME`")
        );
        assert!(
            instructions
                .workspace
                .contains("`\"$JEEVES_EXECUTABLE\" mcp call NAME TOOL JSON`")
        );
    }

    #[test]
    fn instructions_require_current_trust_and_respect_nested_revocation() {
        let tmp = tempfile::tempdir().unwrap();
        let host = GeneralHost::open(tmp.path().join("home")).unwrap();
        let root = tmp.path().join("repo");
        let project = root.join("child");
        fs::create_dir_all(project.join(".agents/skills/demo")).unwrap();
        fs::create_dir_all(project.join(".agents/commands")).unwrap();
        fs::write(tmp.path().join("AGENTS.md"), "parent-secret").unwrap();
        fs::write(root.join("AGENTS.md"), "repo-guidance").unwrap();
        fs::write(
            project.join(".agents/skills/demo/SKILL.md"),
            "# demo-guidance\nprivate-body",
        )
        .unwrap();
        fs::write(project.join(".agents/commands/demo.md"), "hello").unwrap();
        std::os::unix::fs::symlink(tmp.path().join("AGENTS.md"), project.join("AGENTS.md"))
            .unwrap();
        let untrusted = host.turn_instructions(&project, ShellMode::Native, true);
        assert!(!untrusted.workspace.contains("<project>"));
        host.set_project_trust(&root, true).unwrap();
        let enabled = host.turn_instructions(&project, ShellMode::Native, true);
        assert_eq!(enabled.contract, untrusted.contract);
        assert!(
            enabled.workspace.contains("repo-guidance")
                && enabled.workspace.contains("demo-guidance")
        );
        assert!(!enabled.workspace.contains("parent-secret"));
        assert!(!enabled.workspace.contains("private-body"));
        assert!(enabled.workspace.contains(".agents/skills/demo/SKILL.md"));
        let quiet = host.turn_instructions(&project, ShellMode::Native, false);
        assert_eq!(quiet.contract, enabled.contract);
        assert_eq!(quiet.workspace, enabled.workspace);
        assert!(
            enabled.communication.starts_with("<communication>")
                && enabled.communication.ends_with("</communication>")
        );
        assert!(
            enabled
                .communication
                .contains("Give a one-sentence progress update")
        );
        assert!(
            quiet.communication.starts_with("<communication>")
                && quiet.communication.ends_with("</communication>")
        );
        assert!(
            quiet
                .communication
                .contains("Skip unsolicited progress updates")
        );
        assert!(
            !quiet
                .communication
                .contains("Give a one-sentence progress update")
        );
        assert_eq!(
            host.expand_command(&project, "demo", "").as_deref(),
            Some("hello")
        );
        host.set_project_trust(&project, false).unwrap();
        let revoked = host.turn_instructions(&project, ShellMode::Native, true);
        assert_eq!(revoked.workspace, untrusted.workspace);
        assert_eq!(revoked.contract, enabled.contract);
        assert!(host.expand_command(&project, "demo", "").is_none());
    }

    #[test]
    fn catalog_is_ordered_scoped_and_never_loads_arbitrary_body_text() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let host = GeneralHost::open(&home).unwrap();
        let cwd = tmp.path().join("repo");
        for (folder, desc) in [
            (home.join("skills/shared"), "global"),
            (home.join("skills/zulu"), "last"),
            (cwd.join(".agents/skills/shared"), "alternate"),
            (cwd.join(".jeeves/skills/shared"), "preferred"),
            (cwd.join(".jeeves/skills/alpha"), "first"),
        ] {
            fs::create_dir_all(&folder).unwrap();
            fs::write(
                folder.join("SKILL.md"),
                format!("---\ndescription: '{desc} summary'\n---\nbody-secret"),
            )
            .unwrap();
        }
        std::os::unix::fs::symlink(
            home.join("skills/shared"),
            cwd.join(".jeeves/skills/linked"),
        )
        .unwrap();
        fs::create_dir_all(home.join("skills/escape")).unwrap();
        std::os::unix::fs::symlink(
            cwd.join(".jeeves/skills/alpha/SKILL.md"),
            home.join("skills/escape/SKILL.md"),
        )
        .unwrap();
        host.trust_global_skill("shared").unwrap();
        host.trust_global_skill("zulu").unwrap();
        let untrusted = host
            .turn_instructions(&cwd, ShellMode::Native, true)
            .workspace;
        assert!(untrusted.contains("global summary") && !untrusted.contains("first summary"));
        host.set_project_trust(&cwd, true).unwrap();
        let catalog = host
            .turn_instructions(&cwd, ShellMode::Native, true)
            .workspace;
        assert_eq!(
            catalog,
            host.turn_instructions(&cwd, ShellMode::Native, true)
                .workspace
        );
        assert_eq!(catalog.matches("/SKILL.md").count(), 3);
        for blocked in [
            "global summary",
            "alternate summary",
            "body-secret",
            "/linked/",
            "/escape/",
        ] {
            assert!(!catalog.contains(blocked));
        }
        let private = host.turn_instructions(&cwd, ShellMode::Isolated, true);
        assert!(
            !private.workspace.contains("last summary")
                && private.workspace.contains("preferred summary")
        );
        assert!(private.contract.contains("cannot use the network"));
        let preferred = catalog.find("preferred summary").unwrap();
        assert!(catalog.find("first summary").unwrap() < preferred);
        assert!(catalog.find("last summary").unwrap() > preferred);
    }

    #[test]
    fn catalog_changes_stay_out_of_the_contract_and_respect_shell_mode() {
        let tmp = tempfile::tempdir().unwrap();
        let host = GeneralHost::open(tmp.path().join("home")).unwrap();
        let cwd = tmp.path().join("repo");
        let skill = cwd.join(".jeeves/skills/inspect");
        fs::create_dir_all(&skill).unwrap();
        fs::write(
            skill.join("SKILL.md"),
            "# Inspect sample files\nPrivate body",
        )
        .unwrap();
        host.set_project_trust(&cwd, true).unwrap();
        let native = host.turn_instructions(&cwd, ShellMode::Native, true);
        let isolated = host.turn_instructions(&cwd, ShellMode::Isolated, true);

        mcp::add_server(
            &host.inner.general_dir,
            "sample-server",
            McpServer {
                url: Some("http://127.0.0.1:1/mcp".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let changed = host.turn_instructions(&cwd, ShellMode::Native, true);
        assert_eq!(changed.contract, native.contract);
        assert_eq!(changed.communication, native.communication);
        assert!(changed.workspace.contains("Inspect sample files"));
        assert!(changed.workspace.contains("sample-server"));
        assert!(!changed.workspace.contains("Private body"));
        assert!(!changed.workspace.contains("127.0.0.1"));
        let still_isolated = host.turn_instructions(&cwd, ShellMode::Isolated, true);
        assert_eq!(still_isolated.contract, isolated.contract);
        assert_ne!(still_isolated.contract, changed.contract);
        assert!(still_isolated.workspace.contains("Inspect sample files"));
        assert!(!still_isolated.workspace.contains("<mcp>"));

        mcp::remove_server(&host.inner.general_dir, "sample-server").unwrap();
        assert_eq!(
            host.turn_instructions(&cwd, ShellMode::Native, true)
                .workspace,
            native.workspace
        );
        fs::remove_file(skill.join("SKILL.md")).unwrap();
        assert!(
            !host
                .turn_instructions(&cwd, ShellMode::Native, true)
                .workspace
                .contains("Inspect sample files")
        );
    }

    #[test]
    fn skill_catalog_keeps_names_and_fairly_shortens_descriptions() {
        let catalog_of = |count: usize| {
            let mut skills = BTreeMap::new();
            for index in 0..count {
                skills.insert(
                    format!("skill-{index:02}"),
                    (
                        PathBuf::from(format!(
                            "/tmp/project/.jeeves/skills/skill-{index:02}/SKILL.md"
                        )),
                        Some(format!("description-{index:02}-{}", "x".repeat(200))),
                    ),
                );
            }
            skill_catalog(skills)
        };
        let catalog = catalog_of(30);
        assert!(
            catalog.chars().count() <= SKILL_CATALOG_CHARS,
            "{} chars",
            catalog.chars().count()
        );
        assert!(catalog.contains("shortened to fit the context budget"));
        for index in 0..30 {
            assert!(catalog.contains(&format!("skill-{index:02}")));
            assert!(catalog.contains(&format!("/skill-{index:02}/SKILL.md")));
            assert!(catalog.contains(&format!("description-{index:02}-")));
        }
        assert!(!catalog.contains(&"x".repeat(200)));

        // When the names and paths alone use the budget, every description is
        // left out instead of dropping skills from the end of the list.
        let crowded = catalog_of(120);
        assert!(crowded.contains("shortened to fit the context budget"));
        for index in 0..120 {
            assert!(crowded.contains(&format!("skill-{index:02}")));
            assert!(crowded.contains(&format!("/skill-{index:02}/SKILL.md")));
        }
        assert!(!crowded.contains("description-"));

        // Short catalogs are left exactly as they are.
        let one = BTreeMap::from([(
            "inspect".to_owned(),
            (
                PathBuf::from("/tmp/one/SKILL.md"),
                Some("A short summary".to_owned()),
            ),
        )]);
        assert_eq!(
            skill_catalog(one),
            "Read SKILL.md when relevant:\n- inspect — A short summary (/tmp/one/SKILL.md)"
        );
    }

    #[test]
    fn global_skill_changes_need_explicit_user_review() {
        let tmp = tempfile::tempdir().unwrap();
        let host = GeneralHost::open(tmp.path().join("home")).unwrap();
        let cwd = tmp.path().join("repo");
        fs::create_dir_all(&cwd).unwrap();
        let folder = tmp.path().join("home/skills/release");
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("SKILL.md");
        fs::write(&file, "# Release notes draft\nFirst trusted guidance").unwrap();
        let before = host
            .turn_instructions(&cwd, ShellMode::Native, true)
            .workspace;
        assert!(!before.contains("Release notes draft"));
        host.trust_global_skill("release").unwrap();
        let trusted = host
            .turn_instructions(&cwd, ShellMode::Native, true)
            .workspace;
        assert!(trusted.contains("Release notes draft"));
        assert!(host.global_skill_trusted(&file));
        fs::write(&file, "# Release notes draft\nInjected change").unwrap();
        assert!(!host.global_skill_trusted(&file));
        let changed = host
            .turn_instructions(&cwd, ShellMode::Native, true)
            .workspace;
        assert!(!changed.contains("Release notes draft"));
        host.trust_global_skill("release").unwrap();
        assert!(
            host.turn_instructions(&cwd, ShellMode::Native, true)
                .workspace
                .contains("Release notes draft")
        );
        host.distrust_global_skill("release").unwrap();
        assert!(!host.global_skill_trusted(&file));
        assert!(
            !host
                .turn_instructions(&cwd, ShellMode::Native, true)
                .workspace
                .contains("Release notes draft")
        );
    }

    #[test]
    fn trusted_project_files_must_match_their_approved_digests() {
        let tmp = tempfile::tempdir().unwrap();
        let host = GeneralHost::open(tmp.path().join("home")).unwrap();
        let root = tmp.path().join("repo");
        let project = root.join("child");
        fs::create_dir_all(project.join(".agents/skills/demo")).unwrap();
        fs::create_dir_all(project.join(".agents/commands")).unwrap();
        fs::write(root.join("AGENTS.md"), "repo-guidance").unwrap();
        fs::write(
            project.join(".agents/skills/demo/SKILL.md"),
            "# demo-guidance\nbody",
        )
        .unwrap();
        fs::write(project.join(".agents/commands/demo.md"), "hello").unwrap();
        host.set_project_trust(&root, true).unwrap();
        assert_eq!(
            host.project_trust_state(&project),
            Some(ProjectTrustState::Trusted)
        );
        let trusted = host.turn_instructions(&project, ShellMode::Native, true);
        assert!(trusted.workspace.contains("repo-guidance"));
        assert!(trusted.workspace.contains("demo-guidance"));
        assert_eq!(
            host.expand_command(&project, "demo", "").as_deref(),
            Some("hello")
        );

        // A model with bash write access cannot promote edits to instruction
        // files into trusted context by rewriting them.
        fs::write(root.join("AGENTS.md"), "injected-guidance").unwrap();
        assert_eq!(
            host.project_trust_state(&project),
            Some(ProjectTrustState::Changed)
        );
        assert_eq!(host.project_trust(&project), Some(false));
        let changed = host.turn_instructions(&project, ShellMode::Native, true);
        assert!(!changed.workspace.contains("injected-guidance"));
        assert!(!changed.workspace.contains("repo-guidance"));

        // Unchanged files keep loading; only the changed one is withheld.
        assert!(changed.workspace.contains("demo-guidance"));
        fs::write(project.join(".agents/commands/demo.md"), "changed-command").unwrap();
        assert!(host.expand_command(&project, "demo", "").is_none());

        // Re-trusting records the current bytes again.
        host.set_project_trust(&root, true).unwrap();
        assert_eq!(
            host.project_trust_state(&project),
            Some(ProjectTrustState::Trusted)
        );
        let reviewed = host.turn_instructions(&project, ShellMode::Native, true);
        assert!(reviewed.workspace.contains("injected-guidance"));
        assert_eq!(
            host.expand_command(&project, "demo", "").as_deref(),
            Some("changed-command")
        );

        // A new instruction file in a subfolder is not trusted implicitly.
        fs::write(project.join("AGENTS.md"), "child-guidance").unwrap();
        assert_eq!(
            host.project_trust_state(&project),
            Some(ProjectTrustState::Changed)
        );
        let added = host.turn_instructions(&project, ShellMode::Native, true);
        assert!(added.workspace.contains("injected-guidance"));
        assert!(!added.workspace.contains("child-guidance"));
        host.set_project_trust(&root, true).unwrap();
        assert!(
            host.turn_instructions(&project, ShellMode::Native, true)
                .workspace
                .contains("child-guidance")
        );

        // A legacy boolean trust has no digests and needs a fresh review.
        let canonical_root = root.canonicalize().unwrap().to_str().unwrap().to_owned();
        host.update_workspace_prefs(|prefs| {
            prefs
                .trusted
                .insert(canonical_root, ProjectTrust::Decision(true));
        })
        .unwrap();
        assert_eq!(
            host.project_trust_state(&project),
            Some(ProjectTrustState::Changed)
        );
        let legacy = host.turn_instructions(&project, ShellMode::Native, true);
        assert!(!legacy.workspace.contains("child-guidance"));
        assert!(!legacy.workspace.contains("repo-guidance"));
        assert!(host.expand_command(&project, "demo", "").is_none());
        host.set_project_trust(&root, true).unwrap();
        assert!(
            host.turn_instructions(&project, ShellMode::Native, true)
                .workspace
                .contains("child-guidance")
        );
    }
}
