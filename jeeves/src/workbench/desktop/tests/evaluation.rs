//! Deliberately ignored. Reuse the actual transport, turn loop, single tool,
//! cancellation and receipt ledger for both arms of a public benchmark.
use super::*;

pub(super) fn quoted(path: &Path) -> String {
    assert!(path.is_absolute());
    format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
}

#[tokio::test]
#[ignore = "paid, requires an explicit Terra ledger and an isolated trial from evals/desktop"]
async fn desktop_benchmark() {
    let spec_path = std::env::var_os("JEEVES_DESKTOP_CASE").expect("Missing trial");
    let spec_path = Path::new(&spec_path).canonicalize().unwrap();
    let dir = spec_path.parent().unwrap();
    let spec: Value = serde_json::from_slice(&std::fs::read(&spec_path).unwrap()).unwrap();
    let fixed = match spec["arm"].as_str() {
        Some("fixed") => true,
        Some("adaptive" | "background" | "cold" | "warm" | "quick" | "field" | "form") => false,
        _ => panic!("Unknown arm"),
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let fixture = root.join("target/desktop-fixture");
    let _guard = Writer::claim(dir.join("trial.lock"), "trial").unwrap();
    let output = dir.join("trial.json");
    assert!(!output.exists(), "Use a new directory for each trial");
    let receipt = dir.join("receipt.json");
    assert!(
        !receipt.exists(),
        "Never reuse a trial with an outstanding receipt"
    );
    let allowance = std::sync::Arc::new(Allowance::approved());
    let host = GeneralHost::open(crate::home().unwrap()).unwrap();
    assert_eq!(
        std::env::var("JEEVES_LIVE_DESKTOP_SESSION").as_deref(),
        Ok("default")
    );
    let config = host.config();
    let mut connection = host
        .desktop_connection(&config, &config.model)
        .await
        .unwrap();
    if fixed {
        connection.responses = jeeves_models::ResponsesSession::http_only();
    }
    if spec["count_handshake"] == true {
        let limit = allowance.clone();
        connection.responses.allow_upgrade(move || limit.admit(0));
    }
    let _native;
    let mut link = match spec["suite"].as_str() {
        Some("arena") => {
            let python = Path::new(spec["python"].as_str().unwrap());
            let runner = root.join("evals/desktop/arena.py");
            let script = format!(
                "exec {} -B {} {} 2>{}",
                quoted(python),
                quoted(&runner),
                quoted(&spec_path),
                quoted(&dir.join("adapter.log"))
            );
            panel(dir, &script)
        }
        Some("mac") => {
            _native = Writer::claim(fixture.join("smoke.lock"), "native test").unwrap();
            let app = spec["app"].as_str().unwrap();
            assert!(matches!(app, "textedit" | "preview" | "calendar" | "form"));
            let seed = spec["seed"].as_u64().unwrap();
            assert!((1000..10000).contains(&seed));
            let case = format!(
                "mac-{app}-{seed}-{}-{}",
                spec["arm"].as_str().unwrap(),
                std::process::id()
            );
            std::fs::write(fixture.join("case.txt"), case).unwrap();
            std::fs::write(fixture.join("proof.json"), "{}").unwrap();
            let helper = fixture.join("JeevesControl.app/Contents/MacOS/JeevesControl");
            Bridge::new(Panel::open(&helper).unwrap())
        }
        _ => panic!("Use a public Arena game or a dedicated test window"),
    };
    link.fixed_effort = fixed;
    link.cold = spec["arm"] == "cold";
    link.fast_effort = match spec["fast"].as_str() {
        Some("none") => Some(Reasoning::Custom("none".to_owned())),
        Some("low") => Some(Reasoning::Low),
        None => None,
        _ => panic!("Unexpected fast effort"),
    };
    let meter = connection.status.meter.clone();
    let started = connection.status.started;
    let result = tokio::time::timeout(
        Duration::from_secs(240),
        serve(link, connection, Store::open(&receipt).unwrap(), &|n| {
            allowance.admit(n)
        }),
    )
    .await;
    println!("METER {}", meter.evaluation(started.elapsed()));
    if spec["suite"] == "mac" {
        std::fs::copy(fixture.join("proof.json"), &output).unwrap();
        std::fs::write(fixture.join("case.txt"), "normal").unwrap();
    }
    assert!(output.exists(), "Adapter exited without a report");
    let report: Value = serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap();
    assert!(report.get("stage").is_some());
    if matches!(spec["app"].as_str(), Some("preview" | "textedit")) {
        assert_eq!(
            report["testDocumentClosed"], true,
            "Test application or temporary document still open"
        );
    }
    if let Err(e) = result.expect("Evaluation timed out") {
        assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);
    }
    if receipt.exists() {
        let last = Store::<Receipt>::load(&receipt).unwrap();
        assert_ne!(
            last.status, "pending",
            "Unsettled action, stop for inspection"
        );
    }
}
