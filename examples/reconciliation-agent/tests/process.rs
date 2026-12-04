#[cfg(unix)]
#[test]
fn a_fresh_process_at_every_checkpoint_preserves_model_and_effect_counts() {
    let status = std::process::Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/restart.py"))
        .arg(env!("CARGO_BIN_EXE_jeeves-reconciliation-agent"))
        .status()
        .unwrap();
    assert!(status.success());
}
