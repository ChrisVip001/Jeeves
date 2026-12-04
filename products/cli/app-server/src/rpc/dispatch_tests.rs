#[tokio::test]
async fn human_memory_validity_and_provenance_round_trip() {
    let home = tempfile::tempdir().unwrap();
    let pool = jeeves_state::open(&home.path().join("state.db"))
        .await
        .unwrap();
    let server = crate::Server::boot(
        pool,
        jeeves_config::Settings {
            home: home.path().into(),
            provider: "test-unconfigured".into(),
            ..Default::default()
        },
    )
    .await;
    let (row, _) = server
        .engine
        .facts
        .add_consolidated_from("alex", "likes tea", "user", &["chat:1@digest".into()])
        .await
        .unwrap()
        .unwrap();
    let (sink, _) = crate::EventSink::channel();
    let id = jeeves_protocol::RequestId::Number(1);
    let params = serde_json::json!({"factId":row.id.to_string(),"validFrom":null,"validUntil":"2000-01-01T00:00:00Z"});
    let result = super::dispatch(
        &server,
        jeeves_protocol::methods::MEMORY_VALIDITY,
        Some(&params),
        &id,
        &sink,
    )
    .await
    .unwrap();
    let super::Outcome::Value(value) = result else {
        panic!("Expected response");
    };
    assert_eq!(value["changed"], true);
    assert!(
        server
            .engine
            .facts
            .search("tea", 10)
            .await
            .unwrap()
            .is_empty()
    );
    let params = serde_json::json!({"factId":row.id.to_string()});
    let result = super::dispatch(
        &server,
        jeeves_protocol::methods::MEMORY_PROVENANCE,
        Some(&params),
        &id,
        &sink,
    )
    .await
    .unwrap();
    let super::Outcome::Value(value) = result else {
        panic!("Expected response");
    };
    assert_eq!(value["observations"][0]["sourceRefs"][0], "chat:1@digest");
    assert_eq!(value["validUntil"], "2000-01-01T00:00:00+00:00");
    assert_eq!(value["validityOrigin"], "human");
    server
        .engine
        .chat
        .append_exchange("I feel tired today.", "I hear you.", "chat", "test", None)
        .await
        .unwrap();
    let digest = jeeves_state::ledger::digest_of(
        serde_json::to_string(&("user", "I feel tired today."))
            .unwrap()
            .as_bytes(),
    );
    let observation = jeeves_state::facts::TransientObservation {
        source_ref: format!("chat:1@{digest}"),
        quote: "feel tired today".into(),
        confidence: 0.7,
        ttl_hours: 3,
    };
    let (temporary, _) = server
        .engine
        .facts
        .add_transient_from(
            "user",
            "Feels tired today",
            "user",
            std::slice::from_ref(&observation.source_ref),
            &observation,
        )
        .await
        .unwrap()
        .unwrap();
    let params = serde_json::json!({"factId": temporary.id.to_string()});
    let result = super::dispatch(
        &server,
        jeeves_protocol::methods::MEMORY_PROVENANCE,
        Some(&params),
        &id,
        &sink,
    )
    .await
    .unwrap();
    let super::Outcome::Value(value) = result else {
        panic!("Expected response");
    };
    assert_eq!(value["validityOrigin"], "consolidation");
    let assessment: serde_json::Value =
        serde_json::from_str(value["observations"][0]["assessmentJson"].as_str().unwrap()).unwrap();
    assert_eq!(assessment["sourceRef"], observation.source_ref);
    assert_eq!(assessment["confidence"], 0.7);
    assert_eq!(assessment["quote"], "feel tired today");
}

#[tokio::test]
async fn profiles_change_the_same_runtime_before_rpc_admission() -> anyhow::Result<()> {
    use jeeves_config::{Settings, profile::PERSONAL};
    use jeeves_protocol::{RequestId, methods};
    let root = tempfile::tempdir()?;
    let (sink, _) = crate::EventSink::channel();
    let id = RequestId::Number(1);
    for (scope, profile, tokens, computer) in [
        ("personal", PERSONAL.to_owned(), 1024, true),
        (
            "restricted",
            PERSONAL.replace("\"computer-use\", ", "").replace(
                "permission_profile = \"personal\"",
                "permission_profile = \"restricted\"",
            ),
            512,
            false,
        ),
    ] {
        let home = root.path().join(scope);
        std::fs::create_dir_all(home.join("profiles"))?;
        std::fs::write(
            home.join("profiles/jeeves.toml"),
            format!("{profile}\n[runtime]\nmax_tokens = {tokens}\nwrite_enabled = true\n"),
        )?;
        let server = crate::open(&Settings {
            home,
            ..Default::default()
        })
        .await?;
        let super::Outcome::Value(response) =
            super::dispatch(&server, methods::CONFIG_READ, None, &id, &sink)
                .await
                .map_err(|e| anyhow::anyhow!(e.message))?
        else {
            anyhow::bail!("Missing config response")
        };
        assert_eq!(response["config"]["maxTokens"], tokens);
        assert_eq!(server.settings().write_enabled, computer);
        if !computer {
            let registry = crate::enabled_tools(&server.host.tools, &server.settings());
            assert!(registry.get("fetch_url").is_none() && registry.get("write_file").is_none());
            let result = super::dispatch(&server, "browser/observe", None, &id, &sink).await;
            assert!(
                matches!(result, Err(e) if e.code == jeeves_protocol::codes::METHOD_NOT_FOUND && e.message.contains("computer-use"))
            );
        }
    }
    let home = root.path().join("invalid");
    std::fs::create_dir_all(home.join("profiles"))?;
    std::fs::write(
        home.join("profiles/jeeves.toml"),
        PERSONAL.replace("receiver-readback", "phantom"),
    )?;
    assert!(
        crate::open(&Settings {
            home: home.clone(),
            ..Default::default()
        })
        .await
        .is_err()
    );
    assert!(!home.join("state.db").exists());
    Ok(())
}

#[tokio::test]
async fn session_list_pages_only_the_main_conversation() -> anyhow::Result<()> {
    use jeeves_protocol::{RequestId, methods};
    use serde_json::json;

    let home = tempfile::tempdir()?;
    let server = crate::Server::boot(
        jeeves_state::open(&home.path().join("state.db")).await?,
        jeeves_config::Settings {
            home: home.path().into(),
            provider: "test-unconfigured".into(),
            ..Default::default()
        },
    )
    .await;
    let (sink, _) = crate::EventSink::channel();
    for session in ["task-work:a", crate::MAIN_SESSION, "task-work:b"] {
        server
            .engine
            .chat
            .create_session(session, Some(session), None)
            .await?;
    }
    for (params, ids, next) in [
        (json!({}), vec![crate::MAIN_SESSION], None),
        (json!({"limit": 0}), vec![], Some("0")),
        (json!({"cursor": "1"}), vec![], None),
        (json!({"cursor": usize::MAX.to_string()}), vec![], None),
    ] {
        let outcome = super::dispatch(
            &server,
            methods::SESSION_LIST,
            Some(&params),
            &RequestId::Number(1),
            &sink,
        )
        .await
        .map_err(|err| anyhow::anyhow!(err.message))?;
        let super::Outcome::Value(value) = outcome else {
            anyhow::bail!("Missing page")
        };
        let page: jeeves_protocol::SessionListResponse = serde_json::from_value(value)?;
        assert_eq!(
            page.data.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ids
        );
        assert_eq!(page.next_cursor.as_deref(), next);
    }
    Ok(())
}

#[tokio::test]
async fn concurrent_main_session_initialization_preserves_the_selected_policy() -> anyhow::Result<()>
{
    use jeeves_protocol::{PermissionMode, SessionPermissionSetParams};

    let home = tempfile::tempdir()?;
    let pool = jeeves_state::open(&home.path().join("state.db")).await?;
    let server = crate::Server::boot(
        pool,
        jeeves_config::Settings {
            home: home.path().into(),
            provider: "test-unconfigured".into(),
            ..Default::default()
        },
    )
    .await;
    let (sink, _) = crate::EventSink::channel();
    let (one, two) = tokio::join!(
        crate::main_session(&server, &sink),
        crate::main_session(&server, &sink)
    );
    assert!(one.is_ok() && two.is_ok());
    let policy = server.permission_view(crate::MAIN_SESSION).await.unwrap();
    assert_eq!(
        (policy.mode, policy.revision),
        (Some(PermissionMode::Standard), 1)
    );
    server
        .set_permission(
            SessionPermissionSetParams {
                session_id: crate::MAIN_SESSION.into(),
                mode: PermissionMode::ReadOnly,
                expected_revision: 1,
                confirm_full_access: false,
            },
            &sink,
        )
        .await
        .unwrap();
    crate::main_session(&server, &sink).await.unwrap();
    let policy = server.permission_view(crate::MAIN_SESSION).await.unwrap();
    assert_eq!(
        (policy.mode, policy.revision),
        (Some(PermissionMode::ReadOnly), 2)
    );
    assert_eq!(
        server
            .engine
            .chat
            .session(crate::MAIN_SESSION)
            .await?
            .unwrap()
            .title,
        "Jeeves"
    );
    Ok(())
}
