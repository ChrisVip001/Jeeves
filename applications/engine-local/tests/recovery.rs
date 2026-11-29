//! Run the installed command's production entry point in killable processes.
use std::process::Command;

#[cfg(feature = "react")]
const STRATEGIES: &[&str] = &["copy", "react"];
#[cfg(not(feature = "react"))]
const STRATEGIES: &[&str] = &["copy"];

fn scenario(case: &str, strategy: &str) {
    let status = Command::new(if cfg!(windows) { "python" } else { "python3" })
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/process.py"))
        .args([env!("CARGO_BIN_EXE_jeeves-engine-local"), case, strategy])
        .status()
        .unwrap();
    assert!(status.success(), "{strategy} {case}");
}

#[test]
fn kill_before_receiver_accepts() {
    for strategy in STRATEGIES {
        scenario("crash-before", strategy);
    }
}

#[test]
fn kill_after_receiver_accepts() {
    for strategy in STRATEGIES {
        scenario("crash-after", strategy);
    }
}

#[test]
fn stale_denied_and_revoked_authority() {
    for strategy in STRATEGIES {
        scenario("review", strategy);
    }
}

#[cfg(feature = "react")]
#[test]
fn unknown_model_attempt_requires_human_retry() {
    scenario("model", "react");
    scenario("model-after-read", "react");
}

#[cfg(feature = "react")]
#[test]
fn pinned_route_and_untrusted_action() {
    scenario("bad-model", "react");
}

#[test]
fn missing_or_contradictory_receiver_evidence() {
    for strategy in STRATEGIES {
        scenario("evidence", strategy);
    }
}

#[cfg(feature = "react")]
#[test]
fn one_reservation_one_http_request_on_parameter_error() {
    scenario("single-attempt", "react");
}

#[test]
fn expired_approval_requires_a_new_review() {
    scenario("expired", "copy");
}

#[test]
fn unknown_workflow_fails_closed_and_legacy_runs_upgrade() {
    for strategy in STRATEGIES {
        scenario("checkpoint-format", strategy);
    }
}
