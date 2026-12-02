//! Pure logic of `models.rs`: views, provider validation, the current label.
//!
//! The part that needs `Server` (save/switch/remove) is covered by jeeves-config's models unit tests
//! plus smoke coverage — this file only pins the three things that do not depend on process state.

use super::*;
use crate::Server;

fn profile(id: &str, provider: &str, key: Option<&str>) -> cfg::ModelProfile {
    cfg::ModelProfile {
        id: id.to_string(),
        provider: provider.to_string(),
        model: Some("m1".to_string()),
        small_model: None,
        base_url: None,
        credential_slot: Default::default(),
        key_source: key.map(|k| k.to_string()),
        vision: None,
        capabilities: None,
        origin: cfg::ModelOrigin::default(),
        line: cfg::ModelLine::language(),
    }
}

fn save_params(id: &str) -> ModelSaveParams {
    ModelSaveParams {
        id: id.to_string(),
        provider: None,
        model: None,
        small_model: None,
        base_url: None,
        api_key: None,
        key_env: None,
        vision: None,
        capabilities: None,
        make_active: None,
    }
}

#[test]
fn a_platform_profile_rejects_rewrites_but_allows_a_plain_switch() {
    let platform = cfg::ModelProfile {
        origin: cfg::ModelOrigin::Platform,
        line: cfg::ModelLine::language(),
        ..profile("included", "anthropic", None)
    };
    let switch = ModelSaveParams {
        id: "included".into(),
        make_active: Some(true),
        ..save_params("included")
    };
    assert!(
        locked_save_error(Some(&platform), &switch).is_none(),
        "switching to the platform model must stay allowed"
    );

    for (label, change) in [
        (
            "model",
            ModelSaveParams {
                model: Some("other".into()),
                ..switch.clone()
            },
        ),
        (
            "provider",
            ModelSaveParams {
                provider: Some("openai".into()),
                ..switch.clone()
            },
        ),
        (
            "base_url",
            ModelSaveParams {
                base_url: Some("https://elsewhere".into()),
                ..switch.clone()
            },
        ),
        (
            "key",
            ModelSaveParams {
                api_key: Some("sk-x".into()),
                ..switch.clone()
            },
        ),
        (
            "vision",
            ModelSaveParams {
                vision: Some(true),
                ..switch.clone()
            },
        ),
    ] {
        let error = locked_save_error(Some(&platform), &change)
            .unwrap_or_else(|| panic!("{label} must be refused"));
        assert!(error.contains("locked"), "{label}: {error}");
    }

    let byok = profile("mine", "deepseek", None);
    let change = ModelSaveParams {
        model: Some("deepseek-reasoner".into()),
        ..switch
    };
    assert!(
        locked_save_error(Some(&byok), &change).is_none(),
        "BYOK profiles stay fully editable"
    );
    assert!(
        locked_save_error(None, &change).is_none(),
        "a new profile is never locked"
    );
}

#[test]
fn a_platform_profile_cannot_be_removed_but_a_byok_one_can() {
    let platform = cfg::ModelProfile {
        origin: cfg::ModelOrigin::Platform,
        line: cfg::ModelLine::language(),
        ..profile("included", "anthropic", None)
    };
    let error = locked_remove_error(&platform).expect("platform profile is protected");
    assert!(error.contains("cannot be removed"), "{error}");
    assert!(locked_remove_error(&profile("mine", "deepseek", None)).is_none());
}

#[test]
fn views_carry_the_key_pointer_but_never_the_secret() {
    let mut file = cfg::ModelsFile::default();
    cfg::upsert(&mut file, profile("ds", "deepseek", Some("keychain")));
    cfg::upsert(
        &mut file,
        profile("oa", "openai", Some("env:OPENAI_API_KEY")),
    );
    file.active = Some("ds".to_string());

    let out = views(&file);
    assert_eq!(out.len(), 2);
    assert!(out[0].active, "ds is the active profile");
    assert!(!out[1].active);
    assert_eq!(out[0].key_source.as_deref(), Some("keychain"));
    assert_eq!(out[1].key_source.as_deref(), Some("env:OPENAI_API_KEY"));
    let serialized = serde_json::to_string(&out).expect("serialize");
    assert!(
        !serialized.contains("sk-"),
        "the view must not carry keys: {serialized}"
    );
}

#[test]
fn provider_validation_accepts_builtin_and_custom_catalog_ids() {
    let catalog = jeeves_provider::catalog::Catalog::built_in();
    let known = catalog
        .ids()
        .first()
        .copied()
        .expect("at least one vendor in the catalog");
    assert!(provider_entry(&catalog, known).is_ok());

    let err = provider_entry(&catalog, "a vendor that does not exist").unwrap_err();
    assert!(err.contains("unknown provider"), "{err}");
    assert!(
        err.contains(known),
        "the error should list what is available: {err}"
    );

    let dir = tempfile::tempdir().expect("temporary directory");
    std::fs::write(
        dir.path().join("models-catalog.json"),
        r#"[{"id":"mybox","wire":"openai","model":"qwen3:8b","base_url":"http://127.0.0.1:9/v1"}]"#,
    )
    .expect("write the catalog file");
    let extended = jeeves_provider::catalog::Catalog::load(dir.path());
    assert!(provider_entry(&extended, "mybox").is_ok());
}

#[test]
fn the_current_label_names_provider_and_model() {
    let mut settings = jeeves_config::Settings {
        provider: "deepseek".to_string(),
        ..jeeves_config::Settings::default()
    };
    assert_eq!(current_label(&settings).as_deref(), Some("deepseek"));

    settings.model = Some("deepseek-flash".to_string());
    assert_eq!(
        current_label(&settings).as_deref(),
        Some("deepseek / deepseek-flash")
    );

    let empty = jeeves_config::Settings {
        provider: String::new(),
        ..jeeves_config::Settings::default()
    };
    assert_eq!(current_label(&empty), None);
}

async fn server() -> (Server, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("temporary directory");
    let home = dir.path().to_path_buf();
    let pool = jeeves_state::open(&home.join("state.db"))
        .await
        .expect("open the store");
    let server = Server::boot(
        pool,
        jeeves_config::Settings {
            home,
            ..jeeves_config::Settings::default()
        },
    )
    .await;
    server
        .host
        .secrets
        .lock()
        .expect("the secrets lock should not be poisoned")
        .set_backend(jeeves_config::models::SecretBackend::File);
    (server, dir)
}

fn save(id: &str, provider: &str, model: Option<&str>) -> ModelSaveParams {
    ModelSaveParams {
        id: id.to_string(),
        provider: Some(provider.to_string()),
        model: model.map(|m| m.to_string()),
        small_model: None,
        base_url: None,
        api_key: None,
        key_env: Some("JEEVES_TEST_KEY".to_string()),
        vision: None,
        capabilities: None,
        make_active: None,
    }
}

#[tokio::test]
async fn saving_switching_and_removing_end_to_end() {
    let (server, dir) = server().await;

    let first = crate::models::model_save(
        &server.sessions,
        &server.host,
        save("ds", "deepseek", Some("deepseek-flash")),
    )
    .expect("store the first profile");
    assert!(first.active, "once stored it should be the active one");
    assert_eq!(first.key_stored_in, "env:JEEVES_TEST_KEY");
    assert_eq!(first.current.as_deref(), Some("deepseek / deepseek-flash"));

    crate::models::model_save(
        &server.sessions,
        &server.host,
        save("oa", "openai", Some("gpt-5.2")),
    )
    .expect("store the second profile");
    let list = crate::models::model_profiles(&server.host);
    assert_eq!(
        list.active_id.as_deref(),
        Some("oa"),
        "the one saved later became current"
    );
    assert_eq!(list.profiles.len(), 2);
    assert!(list.profiles.iter().all(|p| p.key_source.is_some()));

    let switched = crate::models::model_save(
        &server.sessions,
        &server.host,
        ModelSaveParams {
            provider: None,
            model: None,
            ..save("ds", "", None)
        },
    )
    .expect("switch");
    assert!(switched.active);
    assert_eq!(
        crate::models::model_profiles(&server.host)
            .active_id
            .as_deref(),
        Some("ds"),
        "switched back"
    );
    let back = crate::models::model_profiles(&server.host);
    let ds = back
        .profiles
        .iter()
        .find(|p| p.id == "ds")
        .expect("ds is still there");
    assert_eq!(ds.provider, "deepseek");
    assert_eq!(ds.model.as_deref(), Some("deepseek-flash"));

    let removed = crate::models::model_remove(
        &server.sessions,
        &server.host,
        ModelRemoveParams {
            id: "ds".to_string(),
        },
    )
    .unwrap();
    assert!(removed.removed);
    assert!(removed.active_id.is_none());

    let raw = std::fs::read_to_string(dir.path().join("models.json")).expect("models.json");
    assert!(!raw.contains("sk-"), "no key may appear in the file: {raw}");
    assert!(
        raw.contains("env:JEEVES_TEST_KEY"),
        "the credential pointer should be there: {raw}"
    );
}

#[tokio::test]
async fn an_unknown_provider_is_refused_with_the_list() {
    let (server, _dir) = server().await;
    let err = crate::models::model_save(
        &server.sessions,
        &server.host,
        save("x", "a vendor that does not exist", None),
    )
    .unwrap_err();
    assert!(err.contains("unknown provider"), "{err}");
    assert!(
        err.contains(jeeves_provider::PROVIDERS[0].id),
        "the error should list what is available: {err}"
    );
    assert!(
        crate::models::model_profiles(&server.host)
            .profiles
            .is_empty(),
        "nothing got stored"
    );
}

#[tokio::test]
async fn a_new_profile_needs_a_provider() {
    let (server, _dir) = server().await;
    let err = crate::models::model_save(
        &server.sessions,
        &server.host,
        ModelSaveParams {
            provider: None,
            ..save("bare", "", None)
        },
    )
    .unwrap_err();
    assert!(err.contains("first configuration"), "{err}");
}

#[tokio::test]
async fn a_profile_can_declare_vision_over_the_vendor_default() {
    let (server, _dir) = server().await;
    crate::models::model_save(
        &server.sessions,
        &server.host,
        ModelSaveParams {
            api_key: Some("sk-vision".to_string()),
            key_env: None,
            vision: Some(true),
            ..save("ds", "deepseek", Some("deepseek-v4.1-flash"))
        },
    )
    .expect("store a profile that declares vision");

    assert!(
        server.resolved().expect("it should parse").vision,
        "the parsed result has to carry the declaration, or the door still blocks images"
    );
    assert_eq!(
        crate::models::model_profiles(&server.host).profiles[0].vision,
        Some(true),
        "the list has to show it honestly too"
    );

    crate::models::model_save(
        &server.sessions,
        &server.host,
        ModelSaveParams {
            model: Some("deepseek-v4.1-flash".to_string()),
            key_env: None,
            ..save("ds", "deepseek", None)
        },
    )
    .expect("change the model");
    assert_eq!(
        crate::models::model_profiles(&server.host).profiles[0].vision,
        Some(true),
        "not mentioning vision must not wipe it out"
    );
}

#[tokio::test]
async fn capabilities_are_validated_before_credentials_and_survive_profile_patches() {
    let (server, home) = server().await;
    let mut bad = save("oa", "openai", Some("gpt-6.1-sol"));
    bad.api_key = Some("synthetic-test-secret".into());
    bad.capabilities = Some(jeeves_protocol::ModelCapabilities {
        reasoning_effort: Some("none".into()),
        ..Default::default()
    });
    assert!(crate::models::model_save(&server.sessions, &server.host, bad).is_err());
    assert!(!home.path().join("secrets.json").exists());
    assert!(
        crate::models::model_profiles(&server.host)
            .profiles
            .is_empty()
    );
    let mut params = save("oa", "openai", Some("gpt-6.1-sol"));
    params.capabilities = Some(jeeves_protocol::ModelCapabilities {
        tools: Some(false),
        context_window: Some(100_000),
        reasoning_effort: Some("high".into()),
    });
    crate::models::model_save(&server.sessions, &server.host, params).unwrap();
    let expected = crate::models::model_profiles(&server.host).profiles[0]
        .capabilities
        .clone();
    crate::models::model_save(
        &server.sessions,
        &server.host,
        ModelSaveParams {
            provider: None,
            ..save("oa", "", None)
        },
    )
    .unwrap();
    assert_eq!(
        crate::models::model_profiles(&server.host).profiles[0].capabilities,
        expected
    );
    assert_eq!(
        jeeves_config::models::load_models(home.path()).profiles[0].capabilities,
        expected
    );
    crate::models::model_save(
        &server.sessions,
        &server.host,
        ModelSaveParams {
            capabilities: Some(Default::default()),
            ..save("oa", "openai", None)
        },
    )
    .unwrap();
    assert_eq!(
        crate::models::model_profiles(&server.host).profiles[0].capabilities,
        Some(Default::default())
    );
}

#[tokio::test]
async fn review_unknown_provider_with_endpoint_returns_an_actionable_error() {
    let (server, _dir) = server().await;
    let err = crate::models::model_save(
        &server.sessions,
        &server.host,
        ModelSaveParams {
            base_url: Some("http://localhost:9000/v1".into()),
            ..save("local", "unlisted", Some("demo"))
        },
    )
    .unwrap_err();
    assert!(err.contains("unlisted") && err.contains("models-catalog.json"));
    assert!(
        crate::models::model_profiles(&server.host)
            .profiles
            .is_empty()
    );
}

#[tokio::test]
async fn review_persistence_failure_keeps_the_last_saved_profile() {
    let (server, dir) = server().await;
    crate::models::model_save(
        &server.sessions,
        &server.host,
        save("local", "ollama", Some("first")),
    )
    .unwrap();
    let path = cfg::models_path(dir.path());
    std::fs::rename(&path, dir.path().join("original")).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(
        crate::models::model_save(
            &server.sessions,
            &server.host,
            save("local", "ollama", Some("second"))
        )
        .is_err()
    );
    assert_eq!(
        crate::models::model_profiles(&server.host).profiles[0]
            .model
            .as_deref(),
        Some("first")
    );
}

#[tokio::test]
async fn review_removed_active_profile_releases_its_runtime_configuration() {
    let (server, _dir) = server().await;
    let original = server.settings();
    crate::models::model_save(
        &server.sessions,
        &server.host,
        save("local", "ollama", Some("fixture-only")),
    )
    .unwrap();
    crate::models::model_remove(
        &server.sessions,
        &server.host,
        ModelRemoveParams { id: "local".into() },
    )
    .unwrap();
    let now = server.settings();
    assert_eq!(
        (now.provider, now.model),
        (original.provider, original.model)
    );
}

#[tokio::test]
async fn editing_runtime_settings_keeps_the_custom_catalog_and_preserves_damaged_settings() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("models-catalog.json"), r#"[{"id":"fixture-box","wire":"openai","model":"local","base_url":"http://127.0.0.1:9/v1"}]"#).unwrap();
    let server = Server::boot(
        jeeves_state::open(&dir.path().join("state.db"))
            .await
            .unwrap(),
        jeeves_config::Settings {
            home: dir.path().into(),
            ..Default::default()
        },
    )
    .await;
    crate::models::model_save(
        &server.sessions,
        &server.host,
        ModelSaveParams {
            key_env: None,
            ..save("box", "fixture-box", None)
        },
    )
    .unwrap();
    let patch = jeeves_protocol::SettingsPatch {
        history_turns: Some(7),
        ..Default::default()
    };
    server.apply_config_patch(&patch).unwrap();
    assert_eq!(server.resolved().unwrap().provider_id, "fixture-box");
    let path = dir.path().join("settings.json");
    std::fs::write(&path, "damaged fixture").unwrap();
    assert!(server.apply_config_patch(&patch).is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "damaged fixture");
}

#[tokio::test]
async fn removing_a_profile_can_be_retried_after_credential_cleanup_fails() {
    let (server, dir) = server().await;
    server
        .host
        .secrets
        .lock()
        .unwrap()
        .set_backend(cfg::SecretBackend::File);
    let mut profile = save("review-fixture", "openai", None);
    profile.api_key = Some("synthetic-value".into());
    crate::models::model_save(&server.sessions, &server.host, profile).unwrap();
    let path = dir.path().join("secrets.json");
    let original = std::fs::read(&path).unwrap();
    std::fs::write(&path, "{broken").unwrap();
    let remove = || {
        crate::models::model_remove(
            &server.sessions,
            &server.host,
            ModelRemoveParams {
                id: "review-fixture".into(),
            },
        )
    };
    assert!(remove().is_err());
    assert_eq!(
        crate::models::model_profiles(&server.host).profiles.len(),
        1
    );
    std::fs::write(&path, original).unwrap();
    assert!(remove().unwrap().removed);
    assert!(
        crate::models::model_profiles(&server.host)
            .profiles
            .is_empty()
    );
    assert!(
        !std::fs::read_to_string(path)
            .unwrap()
            .contains("synthetic-value")
    );
}

#[tokio::test]
async fn fallback_targets_skip_unknown_ids_and_the_model_in_use() {
    let (server, dir) = server().await;
    for (id, model) in [
        ("local", "qwen3:8b"),
        ("same", "qwen3:8b"),
        ("spare", "llama4"),
    ] {
        crate::models::model_save(
            &server.sessions,
            &server.host,
            save(id, "ollama", Some(model)),
        )
        .expect("store a keyless profile");
    }
    crate::models::model_routes_save(
        &server.host,
        ModelRoutesSaveParams {
            mode: "fixed".to_string(),
            routes: Vec::new(),
        },
    )
    .expect("saving the table keeps a missing fallback empty");
    std::fs::write(
        dir.path().join("model-routes.json"),
        r#"{"mode":"fixed","fallback":["gone","same","spare"]}"#,
    )
    .expect("write the routes file");
    let current = server
        .resolved_profile("local")
        .expect("resolve the primary");

    let targets = server.fallback_targets(&current);

    let labels: Vec<&str> = targets.iter().map(|(id, _, _)| id.as_str()).collect();
    assert_eq!(
        labels,
        ["spare"],
        "gone does not exist and same repeats the primary"
    );
    assert_eq!(targets[0].1.model, "llama4");
    assert!(!targets[0].2, "an explicit fallback is not a rescue target");

    crate::models::model_routes_save(
        &server.host,
        ModelRoutesSaveParams {
            mode: "auto".to_string(),
            routes: Vec::new(),
        },
    )
    .expect("save the table");
    let kept = jeeves_config::routes::load_routes(dir.path());
    assert_eq!(
        kept.fallback,
        ["gone", "same", "spare"],
        "editing tiers keeps the chain"
    );
}

#[tokio::test]
async fn the_byok_rescue_switch_reaches_the_fallback_chain_end_to_end() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let home = dir.path().to_path_buf();
    std::fs::write(
        home.join("models.json"),
        r#"{"active":"included","profiles":[
            {"id":"included","provider":"ollama","model":"platform-model","base_url":"http://localhost:11434","origin":"platform","line":"language"},
            {"id":"mine","provider":"ollama","model":"own-model","key_source":"file","origin":"byok","line":"language"}
        ]}"#,
    )
    .expect("write models.json");
    let pool = jeeves_state::open(&home.join("state.db"))
        .await
        .expect("open the store");
    let server = Server::boot(
        pool,
        jeeves_config::Settings {
            home: home.clone(),
            ..jeeves_config::Settings::default()
        },
    )
    .await;
    let primary = server
        .resolved_profile("included")
        .expect("the platform profile resolves");

    let before = server.fallback_targets(&primary);
    assert!(
        before.is_empty(),
        "the switch is off by default: {before:?}"
    );

    server
        .apply_config_patch(&jeeves_protocol::SettingsPatch {
            model_auto_switch_to_byok: Some(true),
            ..Default::default()
        })
        .expect("save the switch");
    assert!(server.settings().model_auto_switch_to_byok);

    let after = server.fallback_targets(&primary);
    assert_eq!(after.len(), 1, "one BYOK rescue profile is appended");
    assert_eq!(after[0].0, "mine");
    assert!(after[0].2, "it is marked rescue-only");
}

#[tokio::test]
async fn runtime_switches_report_host_defaults_saved_values_and_registration() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("settings.json"),
        r#"{"writeEnabled":false}"#,
    )
    .unwrap();
    let server = crate::open(&jeeves_config::Settings {
        home: dir.path().into(),
        write_enabled: true,
        ..Default::default()
    })
    .await
    .unwrap();
    let response = server.config_read();
    let write = response.switches.iter().find(|s| s.id == "write").unwrap();
    assert!(write.registered && write.startup_default && !write.enabled);
    assert_eq!(write.saved, Some(false));
    std::fs::write(dir.path().join("settings.json"), "broken").unwrap();
    assert!(server.config_read().settings_file_error.is_some());
}
