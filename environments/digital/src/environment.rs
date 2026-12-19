//! Fixed-name workspace facts. Contents, hidden files and host paths stay out.
use std::path::Path;

pub(super) const PROJECT_FILES: &[&str] = &[
    "AGENTS.md",
    "AGENTS.override.md",
    "README.md",
    "CONTRIBUTING.md",
    "Makefile",
    "justfile",
    "package.json",
    "Cargo.toml",
    "go.mod",
    "pyproject.toml",
    "setup.cfg",
    "setup.py",
    "pytest.ini",
    "conftest.py",
    "tox.ini",
    "pom.xml",
    "build.gradle",
    "Gemfile",
    "CMakeLists.txt",
    "tests",
    "test",
    "testing",
    "src",
];

pub(super) fn initial_entries(root: &Path) -> Vec<&'static str> {
    PROJECT_FILES
        .iter()
        .copied()
        .filter(|file| root.join(file).exists())
        .collect()
}

/// A short factual declaration for the single tool description. No commands
/// or instructions are inferred beyond the manifest and executable names.
pub(super) fn summary(root: &Path, tools: &[&str]) -> String {
    let entries = initial_entries(root);
    let mut parts = Vec::new();
    if !entries.is_empty() {
        parts.push(format!("Project: {}.", entries.join(", ")));
    }
    let has = |name: &str| root.join(name).exists();
    let available = |name: &str| tools.contains(&name);
    // Prefer a repository runner over guesses from a generic packaging file.
    // File contents and user-controlled filenames never enter the declaration.
    let runner = ["tests/runtests.py", "runtests.py"]
        .into_iter()
        .find(|file| root.join(file).is_file());
    let python = ["python", "python3"]
        .into_iter()
        .find(|tool| available(tool));
    let test = if let (Some(script), Some(interpreter)) = (runner, python) {
        Some(format!("{interpreter} {script}"))
    } else if has("Cargo.toml") && available("cargo") {
        Some("cargo test".into())
    } else if [
        "pytest.ini",
        "conftest.py",
        "tests/conftest.py",
        "testing/conftest.py",
    ]
    .iter()
    .any(|file| root.join(file).is_file())
        && available("pytest")
    {
        Some("pytest".into())
    } else if has("package.json") && available("npm") {
        Some("npm test".into())
    } else if has("go.mod") && available("go") {
        Some("go test ./...".into())
    } else {
        None
    };
    if let Some(test) = test {
        parts.push(format!("Test entry: {test}."));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" {}", parts.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_uses_only_fixed_names_and_available_tools() -> std::io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        std::fs::write(root.join("pyproject.toml"), "secret contents")?;
        std::fs::write(root.join("private.py"), "secret")?;
        let tools = ["python3", "pytest", "rg", "apply_patch"];
        let facts = summary(root, &tools);
        assert!(facts.contains("Project: pyproject.toml."), "{facts}");
        assert!(!facts.contains("Test entry:"), "{facts}");
        assert!(!facts.contains("secret") && !facts.contains("private.py"));
        assert_eq!(summary(root, &[]), " Project: pyproject.toml.");
        std::fs::create_dir(root.join("tests"))?;
        std::fs::write(root.join("tests/conftest.py"), "")?;
        assert!(summary(root, &tools).contains("Test entry: pytest."));
        std::fs::write(root.join("tests/runtests.py"), "secret contents")?;
        let facts = summary(root, &tools);
        assert!(facts.contains("Test entry: python3 tests/runtests.py."));
        assert!(!facts.contains("pytest") && !facts.contains("secret"));
        assert!(!summary(root, &[]).contains("Test entry:"));
        Ok(())
    }
}
