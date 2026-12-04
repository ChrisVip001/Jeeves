use super::*;
use jeeves_kernel::domain::{Budget, TriggerSpec};
use jeeves_runtime::mode::ExecutionMode;

struct Case {
    home: tempfile::TempDir,
    mode: Box<dyn ExecutionMode>,
    tools: LedgerTools,
    verifier: pack::ReviewVerifier,
}

impl Case {
    async fn admit(graph: &str, mode: &str, budget: Budget) -> Result<Self> {
        let home = tempfile::tempdir()?;
        let review = review(true);
        let comparison = review.encoded()?;
        let bindings = BTreeMap::from([(
            "report".into(),
            json!({"path":"review.json", "body":comparison}),
        )]);
        let strategy: Box<dyn ExecutionMode> = match mode {
            "workflow" => Box::new(Workflow::load(graph, "case", bindings)?),
            "hybrid" => Box::new(Hybrid::load(graph, "case", bindings, Box::new(Actions))?),
            _ => anyhow::bail!("Unsupported test mode"),
        };
        let verifier = pack::ReviewVerifier::new(&review, mode == "hybrid")?;
        let profile = profile(strategy.kind());
        let binding = profile.bind(
            OWNER,
            &*strategy,
            &[pack::pack()],
            &profile.tools,
            &verifier,
        )?;
        let engine = RuntimeEngine::with_approval_timeout(home.path(), 1).await?;
        engine
            .submit(&Task { budget, ..task() }, "run", binding)
            .await?;
        let tools = LedgerTools {
            home: home.path().into(),
            comparison,
            route: None,
            lose_receipt: false,
        };
        Ok(Self {
            home,
            mode: strategy,
            tools,
            verifier,
        })
    }

    async fn drive(&self) -> Result<RunOutcome> {
        RuntimeEngine::with_approval_timeout(self.home.path(), 1)
            .await?
            .drive(
                OWNER,
                "run",
                &*self.mode,
                &self.tools,
                &self.verifier,
                &[pack::pack()],
            )
            .await
    }
}

#[tokio::test]
async fn wait_requires_its_bound_signal_and_revision_after_reopen() -> Result<()> {
    let trigger = TriggerSpec::Event {
        source: "ledger".into(),
        event_type: "ready".into(),
    };
    let mut graph: Value = serde_json::from_str(pack::WORKFLOW)?;
    graph["start"] = json!("wait");
    graph["nodes"]["wait"] = json!({"kind":"wait","trigger":trigger,"next":"compare"});
    let case = Case::admit(&graph.to_string(), "workflow", Default::default()).await?;
    let RunOutcome::AwaitingExternal { revision, .. } = case.drive().await? else {
        anyhow::bail!("Expected wait")
    };
    let engine = RuntimeEngine::open(case.home.path()).await?;
    assert!(
        engine
            .signal(OWNER, "run", &trigger, revision + 1, json!("data"))
            .await
            .is_err()
    );
    engine
        .signal(OWNER, "run", &trigger, revision, json!("data"))
        .await?;
    assert!(
        engine
            .signal(OWNER, "run", &trigger, revision, json!("data"))
            .await
            .is_err()
    );
    drop(engine);
    assert!(matches!(
        case.drive().await?,
        RunOutcome::AwaitingApproval { .. }
    ));
    Ok(())
}

#[tokio::test]
async fn expiry_and_rejection_preserve_the_original_unwritten_operation() -> Result<()> {
    for expire in [false, true] {
        let case = Case::admit(pack::WORKFLOW, "workflow", Default::default()).await?;
        let RunOutcome::AwaitingApproval { request } = case.drive().await? else {
            anyhow::bail!("Expected approval")
        };
        let engine = RuntimeEngine::open(case.home.path()).await?;
        if expire {
            tokio::time::sleep(std::time::Duration::from_millis(1050)).await;
            assert!(
                engine
                    .decide(OWNER, "run", request.revision, &request.fingerprint, true)
                    .await
                    .is_err()
            );
        } else {
            engine
                .decide(OWNER, "run", request.revision, &request.fingerprint, false)
                .await?;
        }
        drop(engine);
        assert!(matches!(
            case.drive().await?,
            RunOutcome::NeedsAttention { .. }
        ));
        assert!(!case.home.path().join("review.json").exists());
    }
    Ok(())
}

#[tokio::test]
async fn run_limits_hold_across_reopens_before_an_external_effect() -> Result<()> {
    let bounded = Case::admit(
        pack::HYBRID,
        "hybrid",
        Budget {
            tokens: Some(1),
            ..Default::default()
        },
    )
    .await?;
    assert!(matches!(
        bounded.drive().await?,
        RunOutcome::NeedsAttention { .. }
    ));
    assert!(!bounded.home.path().join("review.json").exists());
    let expired = Case::admit(
        pack::WORKFLOW,
        "workflow",
        Budget {
            wall_ms: Some(1),
            ..Default::default()
        },
    )
    .await?;
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    assert!(matches!(
        expired.drive().await?,
        RunOutcome::NeedsAttention { .. }
    ));
    assert!(!expired.home.path().join("review.json").exists());
    Ok(())
}

#[tokio::test]
async fn a_rejected_graph_node_follows_its_declared_failure_branch() -> Result<()> {
    let mut graph: Value = serde_json::from_str(pack::WORKFLOW)?;
    graph["nodes"]["deliver"]["denied"] = json!("refused");
    graph["nodes"]["refused"] = json!({"kind":"fail","reason":"Owner declined the review"});
    let case = Case::admit(&graph.to_string(), "workflow", Default::default()).await?;
    let RunOutcome::AwaitingApproval { request } = case.drive().await? else {
        anyhow::bail!("Expected approval")
    };
    RuntimeEngine::open(case.home.path())
        .await?
        .decide(OWNER, "run", request.revision, &request.fingerprint, false)
        .await?;
    assert!(
        matches!(case.drive().await?, RunOutcome::Failed {reason} if reason.contains("declined"))
    );
    assert!(!case.home.path().join("review.json").exists());
    Ok(())
}

#[tokio::test]
async fn an_elapsed_timer_wakes_once_and_branches_on_verifier_evidence() -> Result<()> {
    let mut graph: Value = serde_json::from_str(pack::WORKFLOW)?;
    graph["start"] = json!("timer");
    graph["nodes"]["timer"] = json!({"kind":"wait","trigger":{"kind":"oneShot","run_at":"2000-01-01T00:00:00Z"},"next":"check"});
    graph["nodes"]["check"] = json!({"kind":"branch","source":"verification","pointer":"/passed","equals":true,"yes":"finish","no":"compare"});
    let case = Case::admit(&graph.to_string(), "workflow", Default::default()).await?;
    assert!(matches!(
        case.drive().await?,
        RunOutcome::AwaitingExternal { .. }
    ));
    assert!(matches!(
        case.drive().await?,
        RunOutcome::AwaitingApproval { .. }
    ));
    Ok(())
}

#[tokio::test]
#[ignore = "requires an operator-selected model profile"]
async fn live_hybrid_investigation_uses_one_model_request_and_one_local_receiver() -> Result<()> {
    let source = std::env::var_os("JEEVES_TEST_MODEL_HOME")
        .map(PathBuf::from)
        .context("Set JEEVES_TEST_MODEL_HOME to the authorized test profile home")?;
    let catalog = jeeves_config::models::read_models(&source)?;
    let selected =
        jeeves_config::models::active_profile(&catalog).context("Missing active test model")?;
    let home = tempfile::tempdir()?;
    let route = LocalProfile::from_catalog(
        &source,
        &selected.id,
        "reconciliation-v1",
        jeeves_config::Settings::load_for(home.path())?,
    )?;
    let review = review(true);
    let comparison = review.encoded()?;
    let bound = digest(&["reconciliation-v1", &comparison, &route.route]);
    let mode = assemble("hybrid", &bound, &comparison)?;
    let verifier = pack::ReviewVerifier::new(&review, true)?;
    let mut registry = CapabilityRegistry::default();
    registry.register(
        pack::MANIFEST,
        pack::pack(),
        &[("ledger-review", &verifier)],
    )?;
    let grants = pack::pack().allowed_tools.into_iter().collect();
    let config = ProfileFile::parse(include_str!("../../../../profiles/reconciliation.toml"))?;
    let (binding, verifier) = config.bind(OWNER, &*mode, mode.id(), &registry, &grants)?;
    let tools = LedgerTools {
        home: home.path().into(),
        comparison,
        route: Some(route),
        lose_receipt: false,
    };
    let engine = RuntimeEngine::open(home.path()).await?;
    engine.submit(&task(), "run", binding).await?;
    let RunOutcome::AwaitingApproval { request } = engine
        .drive(OWNER, "run", &*mode, &tools, &verifier, &[pack::pack()])
        .await?
    else {
        anyhow::bail!("Investigation did not reach review")
    };
    engine
        .decide(OWNER, "run", request.revision, &request.fingerprint, true)
        .await?;
    assert!(matches!(
        engine
            .drive(OWNER, "run", &*mode, &tools, &verifier, &[pack::pack()])
            .await?,
        RunOutcome::Completed { .. }
    ));
    tools.verified_report()?;
    let db = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(home.path().join("state.db"))
            .read_only(true),
    )
    .await?;
    let (requests,input,output):(i64,i64,i64)=sqlx::query_as("SELECT count(*),coalesce(sum(input_tokens),0),coalesce(sum(output_tokens),0) FROM model_requests WHERE run_id='run'").fetch_one(&db).await?;
    let operations: i64 =
        sqlx::query_scalar("SELECT count(*) FROM tool_operations WHERE run_id='run'")
            .fetch_one(&db)
            .await?;
    println!(
        "profile={} requests={requests} input_tokens={input} output_tokens={output} operations={operations}",
        selected.id
    );
    assert_eq!(requests, 1);
    assert!(input > 0 && output > 0);
    Ok(())
}
