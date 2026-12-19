use super::*;

impl GeneralHost {
    pub(super) fn turn_instructions(&self, cwd: &Path) -> String {
        let mut instructions = self.project_instructions(cwd);
        let global_skills = self.inner.home.join("skills");
        if let Ok(entries) = std::fs::read_dir(&global_skills) {
            let mut blocks = Vec::new();
            for entry in entries.flatten() {
                let file = entry.path().join("SKILL.md");
                if let Ok(content) = std::fs::read_to_string(&file) {
                    blocks.push(format!(
                        "{}:\n{}",
                        entry.file_name().to_string_lossy(),
                        content.chars().take(1500).collect::<String>().trim()
                    ));
                }
            }
            if !blocks.is_empty() {
                instructions.push_str("\n\nGlobal skills (apply when relevant):\n");
                instructions.push_str(&blocks.join("\n\n"));
            }
        }
        if let Ok(servers) = crate::general_mcp::list_servers(&self.inner.general_dir)
            && !servers.is_empty()
        {
            let names: Vec<String> = servers
                .into_iter()
                .map(|(name, _)| format!("`{name}`"))
                .collect();
            instructions.push_str(&format!(
                "\n\nConfigured MCP servers: {}. From bash use `agent-general mcp tools NAME` and `agent-general mcp call NAME TOOL JSON` to inspect or call their tools.\n",
                names.join(", ")
            ));
        }

        instructions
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
    ) -> Result<crate::general_state::WorkspacePrefs, String> {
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

    pub(super) fn project_instructions(&self, cwd: &Path) -> String {
        let Some((root, true)) = self.project_scope(cwd) else {
            return INSTRUCTIONS.to_owned();
        };
        let Ok(cwd) = cwd.canonicalize() else {
            return INSTRUCTIONS.to_owned();
        };

        let mut extra = String::new();
        let mut ancestors: Vec<&Path> = cwd
            .ancestors()
            .take_while(|dir| dir.starts_with(&root))
            .collect();
        ancestors.reverse();
        for dir in ancestors {
            for name in ["AGENTS.override.md", "AGENTS.md"] {
                let path = dir.join(name);
                if let Some(text) = read_project_file(&root, &path) {
                    if text.chars().count() <= 32_000 {
                        extra.push_str(&format!(
                            "\n\nProject instructions ({}):\n{}",
                            path.display(),
                            text.trim()
                        ));
                    }
                    break;
                }
            }
        }
        let mut skills = Vec::new();
        for dir in [
            cwd.join(".jeeves").join("skills"),
            cwd.join(".agents").join("skills"),
        ] {
            if dir.canonicalize().is_ok_and(|path| path.starts_with(&cwd))
                && let Ok(entries) = std::fs::read_dir(dir)
            {
                for entry in entries.flatten() {
                    let file = entry.path().join("SKILL.md");
                    if let Some(text) = read_project_file(&cwd, &file) {
                        let summary: String = text.chars().take(600).collect();
                        skills.push(format!(
                            "{}:\n{}",
                            entry.file_name().to_string_lossy(),
                            summary.trim()
                        ));
                    }
                }
            }
        }
        if !skills.is_empty() {
            extra.push_str("\n\nAvailable project skills (read their SKILL.md before use):\n");
            extra.push_str(&skills.join("\n\n"));
        }
        format!("{INSTRUCTIONS}{extra}")
    }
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
            "demo-guidance",
        )
        .unwrap();
        fs::write(project.join(".agents/commands/demo.md"), "hello").unwrap();
        std::os::unix::fs::symlink(tmp.path().join("AGENTS.md"), project.join("AGENTS.md"))
            .unwrap();
        assert_eq!(host.project_instructions(&project), INSTRUCTIONS);
        host.set_project_trust(&root, true).unwrap();
        let instructions = host.project_instructions(&project);
        assert!(instructions.contains("repo-guidance") && instructions.contains("demo-guidance"));
        assert!(!instructions.contains("parent-secret"));
        assert_eq!(
            host.expand_command(&project, "demo", "").as_deref(),
            Some("hello")
        );
        host.set_project_trust(&project, false).unwrap();
        assert_eq!(host.project_instructions(&project), INSTRUCTIONS);
        assert!(host.expand_command(&project, "demo", "").is_none());
    }
}
