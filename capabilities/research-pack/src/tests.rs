use super::*;

fn source(state: &mut State, url: &str, text: &str) {
    state.observations.push(Observation {
        url: url.into(),
        text: text.into(),
        digest: jeeves_state::ledger::digest_of(text.as_bytes()),
        fetched_at: "2026-11-26T10:00:00Z".into(),
        receipt: Some(WebReceipt::Page {
            requested: url.into(),
            effective: Some(url.into()),
            complete: true,
        }),
    });
}

#[test]
fn one_document_can_support_distinct_questions_but_a_mirror_cannot_create_a_conflict() {
    let export = "March electricity exports were 24 GWh.";
    let import = "March electricity imports were 42 GWh.";
    let both = format!("{export} {import}");
    let mut state = State::new(
        vec!["March exports?".into(), "March imports?".into()],
        false,
    );
    source(&mut state, "https://example.test/official", &both);
    source(&mut state, "https://other.test/reprint", &both);
    state
        .record(json!({"action":"record","question":1,"citations":[{"source":1,"quote":export}]}))
        .unwrap();
    assert!(!state.render().1);
    assert!(
        state
            .record(json!({
                "action":"record","question":2,"conflicting":true,
                "citations":[{"source":1,"quote":import},{"source":2,"quote":import}]
            }))
            .is_err()
    );
    state
        .record(json!({"action":"record","question":2,"citations":[{"source":1,"quote":import}]}))
        .unwrap();
    assert!(state.render().1);
    let revised = "March electricity imports were 39 GWh.";
    source(&mut state, "https://example.test/revised", revised);
    state
        .record(json!({
            "action":"record","question":2,"conflicting":true,
            "citations":[{"source":1,"quote":import},{"source":3,"quote":revised}]
        }))
        .unwrap();
    assert!(!state.render().1);
    assert!(state.render().0.contains("conflicting excerpts"));
    assert!(
        state
            .record(json!({
                "action":"record","question":2,"citations":[{"source":3,"quote":revised}]
            }))
            .is_err()
    );
}

#[test]
fn user_scope_and_source_identity_are_bounded() {
    assert!(command("/web_research_not_a_command", QUICK).is_none());
    assert!(command(QUICK, QUICK).unwrap().is_err());
    assert_eq!(
        command("/web_research\n A?\n B?", QUICK)
            .unwrap()
            .unwrap()
            .questions,
        ["A?", "B?"]
    );
    assert!(source_url("https://user:password@example.test/").is_err());
    assert!(source_url("file:///tmp/example").is_err());
    assert_eq!(
        source_url("https://example.test/page?date=4#table").unwrap(),
        "https://example.test/page?date=4"
    );
}

#[test]
fn required_sources_survive_restore_and_need_a_bound_read_for_completion() {
    let request = command(
        "/web_research\nRead [the report](https://example.test/wiki/Report_(May)) and https://example.test/update。\nsource https://example.test/update#top",
        QUICK,
    )
    .unwrap()
    .unwrap();
    let report = "https://example.test/wiki/Report_(May)";
    let update = "https://example.test/update";
    assert_eq!(request.required_sources, [update, report]);
    assert_eq!(request.questions.len(), 1);

    let mut state = State::new(request.questions, true);
    state.required_sources = request.required_sources;
    let text = "Capacity was 68 percent.";
    source(&mut state, report, text);
    state
        .record(json!({"action":"record","question":1,"citations":[{"source":1,"quote":text}]}))
        .unwrap();
    source(&mut state, update, "Update.");
    state.observations[1].receipt = None;
    let saved = serde_json::to_string(&state).unwrap();
    let mut restored = serde_json::from_str::<State>(&saved).unwrap().restore();
    let (reply, complete) = restored.render();
    assert!(!complete && reply.contains(&format!("Required source unread: <{update}>")));
    source(&mut restored, update, "Update.");
    assert!(restored.render().1);
}

#[test]
fn confirmation_wording_does_not_block_a_verbatim_record_while_context_keeps_gaps_open() {
    let quote = "Capacity was 68 percent on May 4.";
    let mut state = State::new(
        vec![
            "Read https://example.test/report, then confirm the capacity on May 4.".into(),
            "请打开 https://example.test/report，确认 5 月 5 日的水位。".into(),
        ],
        false,
    );
    source(&mut state, "https://example.test/report", quote);
    state
        .record(json!({"action":"record","question":1,"citations":[{"source":1,"quote":quote}]}))
        .unwrap();
    state
        .record(json!({
            "action":"context","question":2,
            "citations":[{"source":1,"quote":quote}],
            "gap":"No reading for May 5 was established."
        }))
        .unwrap();
    let (report, complete) = state.render();
    assert!(!complete);
    assert_eq!(report.matches("Unresolved:").count(), 1);
    assert_eq!(report.matches("Background excerpts").count(), 1);
    assert_eq!(state.status()["questions"][0]["state"], "excerpt-recorded");
    assert_eq!(state.status()["questions"][1]["state"], "unresolved");
}

#[test]
fn builtin_packs_exclude_domain_scenarios_while_owner_installed_packs_resolve() {
    let builtin: Vec<_> = capability_pack::CapabilityPackRegistry::builtin_specs()
        .into_iter()
        .map(|spec| spec.id)
        .collect();
    assert_eq!(builtin, [ID, capability_pack::REVIEWED_DOCUMENT_ID]);
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join("capability-packs")).unwrap();
    std::fs::write(
        home.path().join("capability-packs/custom-pack.json"),
        r#"{"active":"1.0.0","releases":{"1.0.0":{"rules":"Read the approved gauge first.","sources":{"gauge":{"tool":"read_gauge","arguments":{"unit":"kpa"}}}}}}"#,
    )
    .unwrap();
    let resolved =
        capability_pack::CapabilityPackRegistry::resolve(home.path(), "custom-pack").unwrap();
    assert_eq!(resolved.allowed_tools, ["read_gauge"]);
}

#[test]
fn bounded_search_reserves_reads_without_blocking_a_refinement_after_irrelevant_leads() {
    let mut state = State::new(vec!["one".into(), "two".into(), "three".into()], false);
    assert!(state.charge_web(false).is_ok());
    state.leads = (1..=3)
        .map(|i| format!("https://example.test/{i}"))
        .collect();
    assert!(state.charge_web(false).is_err());
    assert_eq!(state.attempts, 1);
    state.dismissed.push(state.leads[0].clone());
    assert!(state.charge_web(false).is_ok());
    assert!(state.charge_web(false).is_err());
    assert!(state.charge_web(true).is_ok());
}

#[test]
fn bound_observation_preserves_final_url_and_rejects_unbound_or_partial_reads() {
    let original = "https://example.test/old?date=4";
    let effective = "https://example.test/report?date=4";
    let text = "Capacity was 68 percent on May 4.";
    for (url, complete) in [(None, true), (Some(effective), false)] {
        let capture = WebReadCapture::direct();
        capture.set(WebReceipt::Page {
            requested: original.into(),
            effective: url.map(str::to_owned),
            complete,
        });
        assert!(Observation::new(original, &capture, text).is_err());
    }
    let capture = WebReadCapture::direct();
    capture.set(WebReceipt::Page {
        requested: original.into(),
        effective: Some(effective.into()),
        complete: true,
    });
    assert!(Observation::new(effective, &capture, text).is_err());
    let mut state = State::new(vec!["Capacity on May 4?".into()], false);
    state
        .observations
        .push(Observation::new(original, &capture, text).unwrap());
    assert!(!state.eligible(original) && !state.eligible(effective));
    state
        .record(json!({"action":"record","question":1,"citations":[{"source":1,"quote":text}]}))
        .unwrap();
    let (reply, complete) = state.render();
    assert!(complete && reply.contains(effective) && !reply.contains(original));
}

#[test]
fn restoring_legacy_and_modified_observations_discards_their_bindings_and_preserves_source_ids() {
    let url = "https://example.test/record";
    let quote = "Capacity was 68 percent.";
    let mut state = State::new(vec!["Capacity?".into(), "Test?".into()], true);
    source(&mut state, url, quote);
    source(&mut state, "https://example.test/changed", quote);
    let record = |question: usize, id: usize| json!({"action":"record","question":question,"citations":[{"source":id,"quote":quote}]});
    state.record(record(1, 1)).unwrap();
    state.record(record(2, 2)).unwrap();
    let mut serialized = serde_json::to_value(state).unwrap();
    serialized["observations"][0]
        .as_object_mut()
        .unwrap()
        .remove("receipt");
    serialized["observations"][1]["text"] = json!(format!("Altered copy: {quote}"));
    let mut restored = serde_json::from_value::<State>(serialized)
        .unwrap()
        .restore();
    assert_eq!(restored.observation_count(), 0);
    assert_eq!(restored.status()["sources"], json!([]));
    assert!(restored.eligible(url));
    assert!(restored.record(record(1, 1)).is_err());
    assert!(!restored.render().1);
    assert!(!restored.render().0.contains(quote));
    source(&mut restored, url, quote);
    restored.record(record(1, 3)).unwrap();
    assert_eq!(restored.status()["sources"][0]["id"], 3);
}

#[test]
fn projection_cuts_view_without_changing_the_receipt_body_or_digest() {
    let url = "https://example.test/record";
    let mut state = State::new(vec!["Capacity?".into()], false);
    let body = format!("{}\nCapacity was 68 percent.", "一".repeat(MAX_DISPLAY));
    source(&mut state, url, &body);
    let saved = serde_json::to_string(&state).unwrap();
    let restored = serde_json::from_str::<State>(&saved).unwrap().restore();
    let observation = restored.observation(1).unwrap();
    assert_eq!(observation.display().chars().count(), MAX_DISPLAY);
    assert_eq!(observation.text, body);
    assert!(observation.matches_quote("Capacity was 68 percent."));
}

#[test]
fn follow_ups_steer_gaps_without_deciding_completeness() {
    let mut state = State::new(vec!["2025 output and its main driver?".into()], false);
    assert_eq!(state.status()["coverage"], json!({"resolved":0,"total":1}));
    assert_eq!(state.status()["openGaps"][0]["gap"], "no excerpt recorded");
    let add = |state: &mut State, question: usize, text: &str| {
        state.follow_up(json!({"action":"followup","question":question,"text":text}))
    };
    add(&mut state, 1, "What drove 2025 output growth?").unwrap();
    assert!(add(&mut state, 1, "what drove 2025 output growth?").is_err());
    assert!(add(&mut state, 2, "Nested sub-question?").is_err());
    assert!(add(&mut state, 9, "Unknown parent?").is_err());
    add(&mut state, 1, "Which agency publishes 2025 output?").unwrap();
    assert!(add(&mut state, 1, "A third sub-question?").is_err());
    let status = state.status();
    assert_eq!(status["questions"][1]["followUpOf"], 1);
    assert_eq!(status["openGaps"][0]["followUps"], json!([2, 3]));
    assert_eq!(status["coverage"]["total"], 1);

    let driver = "Output grew mainly because of new export demand.";
    let output = "Total 2025 output was 31 million tonnes.";
    source(
        &mut state,
        "https://example.test/report",
        &format!("{output} {driver}"),
    );
    state
        .record(json!({"action":"record","question":2,"citations":[{"source":1,"quote":driver}]}))
        .unwrap();
    let (text, complete) = state.render();
    assert!(!complete);
    assert!(text.contains("Follow-up · What drove 2025 output growth?"));
    state
        .record(json!({"action":"record","question":1,"citations":[{"source":1,"quote":output},{"source":1,"quote":driver}]}))
        .unwrap();
    assert!(state.render().1);
    assert_eq!(state.status()["coverage"], json!({"resolved":1,"total":1}));
    assert!(add(&mut state, 1, "Too late now?").is_err());
}

#[test]
fn restored_follow_up_lineage_is_checked() {
    let mut state = State::new(vec!["A question?".into(), "B question?".into()], false);
    state
        .follow_up(json!({"action":"followup","question":1,"text":"Narrower A?"}))
        .unwrap();
    let mut data = serde_json::to_value(&state).unwrap();
    data["parents"] = json!([null, 2, 0]);
    let restored = serde_json::from_value::<State>(data.clone())
        .unwrap()
        .restore();
    assert_eq!(restored.parent(1), None);
    assert_eq!(restored.parent(2), Some(0));
    data["parents"] = json!([null, 0, 1]);
    let nested = serde_json::from_value::<State>(data).unwrap().restore();
    assert_eq!(nested.parent(1), Some(0));
    assert_eq!(nested.parent(2), None);
    let legacy = json!({"questions":["Old?"],"observations":[],"bindings":[null],
        "attempts":0,"limit":4,"dismissed":[]});
    let legacy = serde_json::from_value::<State>(legacy).unwrap().restore();
    assert_eq!(legacy.status()["coverage"]["total"], 1);
}

#[test]
fn registry_and_admission_agree_on_an_installed_research_release() {
    let home = tempfile::tempdir().unwrap();
    let (bundled, _) = capability_pack::Pin::admit(home.path(), ID).unwrap();
    let reg = home.path().join("capability-packs");
    std::fs::create_dir(&reg).unwrap();
    let path = reg.join(format!("{ID}.json"));
    let declaration = json!({"rules":"Reviewed guidance","sources":{}});
    std::fs::write(
        &path,
        json!({"active":"v2","releases":{"v2":declaration}}).to_string(),
    )
    .unwrap();
    assert!(bundled.restore(home.path()).is_err());
    let (pin, _) = capability_pack::Pin::admit(home.path(), ID).unwrap();
    let spec = capability_pack::CapabilityPackRegistry::entries(home.path())
        .into_iter()
        .collect::<anyhow::Result<Vec<_>>>()
        .unwrap()
        .into_iter()
        .find(|p| p.id == ID)
        .unwrap();
    assert_eq!(spec.version, "v2");
    assert_eq!(json!(pin)["digest"], spec.digest);
    std::fs::write(&path, json!({"active":"v3","releases":{"v2":declaration,"v3":{"rules":"New guidance","sources":{}}}}).to_string()).unwrap();
    assert_eq!(
        pin.restore(home.path()).unwrap().public_rules().unwrap().0,
        "Reviewed guidance"
    );
}
