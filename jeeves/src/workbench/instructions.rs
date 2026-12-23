use super::*;
use contract::{PromptSections, TurnInstructions};

use std::{fmt::Write as _, io::Read};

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
    let text = String::from_utf8_lossy(&bytes);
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

impl GeneralHost {
    pub fn project_skill_paths(cwd: &Path) -> BTreeMap<String, PathBuf> {
        skill_paths(cwd, &[".jeeves/skills", ".agents/skills"])
    }

    pub fn global_skill_paths(&self) -> BTreeMap<String, PathBuf> {
        skill_paths(&self.inner.home, &["skills"])
    }

    pub(super) fn turn_instructions(
        &self,
        cwd: &Path,
        shell: ShellMode,
        progress_updates: bool,
    ) -> TurnInstructions {
        let mut workspace = PromptSections::default();
        let trusted_root = self
            .project_scope(cwd)
            .and_then(|(root, trusted)| trusted.then_some(root));
        if let Some(root) = &trusted_root
            && let Some(project) = project_instructions(cwd, root, shell)
        {
            workspace.set("project", project);
        }
        let mut skills = if shell == ShellMode::Native {
            self.global_skill_paths()
        } else {
            BTreeMap::new()
        };
        if trusted_root.is_some() {
            skills.extend(Self::project_skill_paths(cwd));
        }
        if !skills.is_empty() {
            let mut catalog = String::from("Read SKILL.md when relevant:");
            for (name, path) in skills {
                let summary = description(&path)
                    .map(|s| format!(" — {s}"))
                    .unwrap_or_default();
                write!(catalog, "\n- {name}{summary} ({})", path.display())
                    .expect("writing to String cannot fail");
            }
            workspace.set("skills", catalog);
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
    fn project_scope(&self, cwd: &Path) -> Option<(PathBuf, bool)> {
        let prefs = self.workspace_prefs();
        let cwd = cwd.canonicalize().ok()?;
        cwd.ancestors().find_map(|dir| {
            prefs
                .trusted
                .get(dir.to_str()?)
                .map(|&trusted| (dir.to_owned(), trusted))
        })
    }

    pub fn project_trust(&self, cwd: &Path) -> Option<bool> {
        self.project_scope(cwd).map(|(_, trusted)| trusted)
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
        self.update_workspace_prefs(|prefs| {
            prefs.trusted.insert(key, trusted);
        })
    }

    pub fn expand_command(&self, cwd: &Path, name: &str, args: &str) -> Option<String> {
        let cwd = cwd.canonicalize().ok()?;
        if self.project_trust(&cwd) != Some(true) {
            return None;
        }
        expand_custom_command(&cwd, name, args)
    }
}

fn project_instructions(cwd: &Path, trusted_root: &Path, shell: ShellMode) -> Option<String> {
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
            if let Some(text) = read_project_file(root, &path) {
                if text.chars().count() <= 32_000 {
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
    }
    (!extra.is_empty()).then_some(extra)
}

fn read_project_file(root: &Path, path: &Path) -> Option<String> {
    let file = path.canonicalize().ok()?;
    if !file.starts_with(root) || !file.is_file() {
        return None;
    }
    std::fs::read_to_string(file).ok()
}

/// Expand a project user command from `.jeeves/commands/<name>.md` or
/// `.agents/commands/<name>.md`; `$ARGUMENTS` is replaced with the command tail.
fn expand_custom_command(cwd: &Path, name: &str, args: &str) -> Option<String> {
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
        .find_map(|path| read_project_file(cwd, path))?;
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
        host.set_project_trust(&cwd, true).unwrap();
        let native = host.turn_instructions(&cwd, ShellMode::Native, true);
        let isolated = host.turn_instructions(&cwd, ShellMode::Isolated, true);

        fs::write(
            skill.join("SKILL.md"),
            "# Inspect sample files\nPrivate body",
        )
        .unwrap();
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
        fs::remove_file(skill.join("SKILL.md")).unwrap();
        assert_eq!(
            host.turn_instructions(&cwd, ShellMode::Native, true)
                .workspace,
            native.workspace
        );
    }
}
