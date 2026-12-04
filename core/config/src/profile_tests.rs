use super::*;
use std::{fs, path::Path};

const CODING: &str = include_str!("../../../capabilities/coding/capability.toml");
const COMPUTER: &str = include_str!("../../../capabilities/computer-use/capability.toml");
const PERSONAL_OPS: &str = include_str!("../../../capabilities/personal-ops/capability.toml");
const RESEARCH: &str = include_str!("../../../capabilities/deep-research/capability.toml");
const INSTALLED: &[&str] = &[CODING, COMPUTER, PERSONAL_OPS, RESEARCH];

fn write(home: &Path, relative: &str, value: &str) -> Result<()> {
    let file = home.join(relative);
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(file, value)?;
    Ok(())
}

#[test]
fn scoped_assets_bind_content_and_bound_saved_permissions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let initial = LoadedProfile::personal(home)?;
    write(home, "profiles/personas/jeeves.zh.md", "Custom persona")?;
    let changed = LoadedProfile::personal(home)?;
    assert_ne!(initial.revision, changed.revision);
    assert_eq!(
        changed.behavior().persona.as_deref(),
        Some("Custom persona")
    );
    write(
        home,
        "profiles/jeeves.toml",
        &PERSONAL
            .replace(
                "permission_profile = \"personal\"",
                "permission_profile = \"restricted\"",
            )
            .replace(
                "experience_learning = \"enabled\"",
                "experience_learning = \"off\"",
            ),
    )?;
    write(
        home,
        "settings.json",
        r#"{"execEnabled":true,"writeEnabled":true}"#,
    )?;
    let s = crate::Settings::load_for(home)?;
    assert!(!s.write_enabled && !s.exec_enabled && !s.learns_automatically());
    Ok(())
}

#[test]
fn invalid_assets_and_unknown_references_fail_before_execution() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let catalog = PackCatalog::load(home, INSTALLED)?;
    for broken in [
        PERSONAL.replace("personas/jeeves.zh.md", "../secret.md"),
        PERSONAL.replace("max_steps =", "typo ="),
        PERSONAL.replace("\"autonomous\"", "\"unavailable\""),
    ] {
        write(home, "profiles/jeeves.toml", &broken)?;
        assert!(LoadedProfile::personal(home).is_err());
    }
    for broken in [
        PERSONAL.replace("\"coding\"", "\"typo\""),
        PERSONAL.replace("receiver-readback", "typo"),
        PERSONAL.replace("workflows/email.json", "workflows/missing.json"),
    ] {
        write(home, "profiles/jeeves.toml", &broken)?;
        assert!(
            catalog
                .validate(&LoadedProfile::personal(home)?.behavior())
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn explicit_activation_precedes_intent_and_overrides_only_narrow() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut b = LoadedProfile::personal(home)?.behavior();
    let installed = PackCatalog::load(home, INSTALLED)?;
    b.dynamic = true;
    let denied = installed.excluded_tools(Some(&b), Some("/code research in a browser"));
    assert!(denied.contains("research_evidence") && denied.contains("browser_act"));
    assert!(!denied.contains("find_symbol"));
    assert!(installed.recognizes_command("coding", Some(&b), "/code research"));
    assert!(!installed.recognizes_command("coding", Some(&b), "/other research"));
    write(
        home,
        "capabilities/coding/capability.toml",
        &CODING.replace(r#"commands = ["/code"]"#, "commands = []"),
    )?;
    let without_command = PackCatalog::load(home, INSTALLED)?;
    b.dynamic = false;
    assert!(!without_command.recognizes_command("coding", Some(&b), "/code"));
    b.dynamic = true;
    let path = "capabilities/coding/capability.toml";
    write(
        home,
        path,
        &CODING.replace(
            "entry_tools = [\"repo_map\", \"find_symbol\"]",
            "entry_tools = [\"repo_map\"]",
        ),
    )?;
    let narrowed = PackCatalog::load(home, INSTALLED)?;
    assert_ne!(narrowed.revision, installed.revision);
    assert!(
        narrowed
            .excluded_tools(Some(&b), Some("/code"))
            .contains("find_symbol")
    );
    b.dynamic = false;
    b.capabilities.remove("coding");
    assert!(
        narrowed
            .excluded_tools(Some(&b), Some("/code"))
            .contains("repo_map")
    );
    write(home, path, &CODING.replace("repo_map", "smtp_submit"))?;
    assert!(PackCatalog::load(home, INSTALLED).is_err());
    Ok(())
}
