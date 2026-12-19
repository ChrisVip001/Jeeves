use agent_personal::Overview;
use std::io;
use std::process::Command;

#[test]
fn ask_rejects_ambiguous_context_or_missing_stdin_key() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("demo");
    let demo = Command::new(env!("CARGO_BIN_EXE_agent-personal"))
        .arg("init")
        .arg(&path)
        .output()?;
    assert!(demo.status.success());
    let original = std::fs::read(&path)?;
    let usage = "agent-personal ask";
    for (extra, expected) in [
        (&["--commitment", "duty"][..], usage),
        (&["--preference", "x", "1", "--preference", "y", "2"], usage),
        (&["--commitment", "duty", "0"], usage),
        (&["--api-key", "forbidden-argument", "1"], usage),
        (&["--preference", "pickup/wednesday", "1"], "API key"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_agent-personal"))
            .arg("ask")
            .arg(&path)
            .args(["gpt", "gpt-test", "Advise me"])
            .args(extra)
            .stdin(std::process::Stdio::null())
            .output()?;
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains(expected), "{error}");
        assert!(!error.contains("forbidden-argument"));
        assert_eq!(std::fs::read(&path)?, original);
    }
    Ok(())
}

#[test]
fn fresh_account_without_fixtures_supports_revisioned_reminders_and_forgetting() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("account");
    let run = |name: &str, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_agent-personal"))
            .arg(name)
            .arg(&path)
            .args(args)
            .output()
    };
    assert!(!run("query", &[])?.status.success());
    assert!(run("init", &[])?.status.success());
    assert!(
        run("prefer", &["food", "0", "rice", "owner", "1"])?
            .status
            .success()
    );
    assert!(!run("forget", &["food", "0", "1"])?.status.success());
    assert!(run("forget", &["food", "1", "2"])?.status.success());
    assert!(
        run("remind", &["note", "read", "request", "6", "3"])?
            .status
            .success()
    );
    assert!(
        run("reschedule", &["note", "1", "8", "4"])?
            .status
            .success()
    );
    assert_eq!(run("next", &[])?.stdout, b"8\n");
    let view: Overview = serde_json::from_slice(&run("tick", &["8"])?.stdout)?;
    assert_eq!(view.inbox.len(), 1);
    assert_eq!(view.inbox[0].revision, 2);
    assert!(view.preferences["food"].value.is_none());
    Ok(())
}
