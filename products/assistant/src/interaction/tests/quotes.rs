use super::*;
use jeeves_provider::mock::Mock;
use std::{fs, path::Path};

const CSV: &str = "North,before,200,12\nNorth,after,200,8\nSouth,before,150,9\n";
const REPAIR: &str = r#"{"0":["North,before,200,12","South,before,150,9"]}"#;

async fn run(
    content: serde_json::Value,
    reviews: &[&str],
    approved: bool,
) -> (Option<serde_json::Value>, Vec<String>, Arc<Mock>) {
    let (_home, server, _) = setup_with_settings(jeeves_config::Settings {
        approval: "on-request".into(),
        approval_timeout_secs: 5,
        ..Default::default()
    })
    .await;
    let packet = tempfile::tempdir().unwrap();
    let cwd = packet.path().canonicalize().unwrap();
    fs::write(cwd.join("packet.csv"), CSV).unwrap();
    fs::write(cwd.join("method.txt"), "only cite measured results").unwrap();
    let output = cwd.join("findings.json");
    let mut replies = vec![Mock::tool_use(
        "write",
        "WriteFile",
        json!({
            "path":"findings.json", "content":content.to_string()
        }),
    )];
    replies.extend(reviews.iter().map(|review| Mock::text(review)));
    replies.push(Mock::text("Done"));
    let model = Arc::new(Mock::new(replies));
    server.install_provider(Resolved {
        client: model.clone(),
        ..server.resolved().unwrap()
    });
    let (sink, mut frames) = EventSink::channel();
    let answerer = tokio::spawn({
        let server = server.clone();
        let output = output.clone();
        async move {
            let mut previews = Vec::new();
            while let Some(frame) = frames.recv().await {
                if let Frame::Notification(ServerNotification::ApprovalRequested(ask)) = frame {
                    assert!(!output.exists());
                    previews.push(ask.args_preview);
                    assert!(server.answer_approval(
                        &ask.turn_id,
                        &ask.request_id,
                        approved,
                        RememberScope::Once
                    ));
                }
            }
            previews
        }
    });
    submit_main(
        &server,
        TurnStartParams {
            message: "Write the source findings".into(),
            cwd: Some(cwd.to_string_lossy().into_owned()),
            local_source_scope: Some(LocalSourceScope {
                source_paths: vec!["packet.csv".into(), "method.txt".into()],
                output_path: Some("findings.json".into()),
                verify_quotes: Some(true),
            }),
            ..Default::default()
        },
        RequestId::Number(1),
        &sink,
    )
    .await
    .unwrap();
    drop(sink);
    assert_eq!(fs::read_to_string(cwd.join("packet.csv")).unwrap(), CSV);
    let previews = answerer.await.unwrap();
    let document =
        Path::is_file(&output).then(|| serde_json::from_slice(&fs::read(output).unwrap()).unwrap());
    (document, previews, model)
}

fn findings(source: &str, quote: &str) -> serde_json::Value {
    json!({"count": {"status": "confirmed", "value": 12, "evidence": [
        {"source": source, "quote": quote},
        {"source": "method.txt", "quote": "cite measured results"}
    ]}})
}

#[tokio::test]
async fn local_quote_repair_precedes_approval_and_changes_only_failed_quotes() {
    let draft = findings("packet.csv", "North,before,200,12\nSouth,before,150,9");
    let mut expected = draft.clone();
    expected["count"]["evidence"] = json!([
        {"source":"packet.csv","quote":"North,before,200,12"},
        {"source":"packet.csv","quote":"South,before,150,9"},
        {"source":"method.txt","quote":"cite measured results"},
    ]);
    for approved in [true, false] {
        let (output, previews, model) = run(draft.clone(), &[REPAIR], approved).await;
        let [preview] = previews.as_slice() else {
            panic!("expected one approval: {previews:?}")
        };
        let preview: serde_json::Value = serde_json::from_str(preview).unwrap();
        let approved_content: serde_json::Value =
            serde_json::from_str(preview["content"].as_str().unwrap()).unwrap();
        assert_eq!(approved_content, expected);
        assert_eq!(output.is_some(), approved);
        if let Some(output) = output {
            assert_eq!(output, expected);
        }
        let calls = model.received.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert!(calls[1].tools.is_empty());
        assert!(
            calls[1]
                .system_text()
                .unwrap()
                .contains("Jeeves quote repair")
        );
        let repair = calls[1].messages[0].text();
        assert!(repair.contains("packet.csv"));
        assert!(!repair.contains("method.txt"));
        let write = calls[2]
            .messages
            .iter()
            .flat_map(|m| &m.content)
            .find_map(|block| match block {
                jeeves_provider::ContentBlock::ToolUse { name, input, .. }
                    if name == "write_file" =>
                {
                    Some(input)
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(write, &preview);
    }
}

#[tokio::test]
async fn quote_repair_is_used_only_when_the_authorized_quote_needs_it() {
    let (output, approval, model) =
        run(findings("packet.csv", "North,before,200,12"), &[], true).await;
    assert!(output.is_some());
    assert_eq!(approval.len(), 1);
    assert_eq!(model.received.lock().unwrap().len(), 2);

    let (output, approval, model) = run(findings("../private.csv", "unknown"), &[], true).await;
    assert!(output.is_none() && approval.is_empty());
    assert_eq!(model.received.lock().unwrap().len(), 1);

    let (output, approval, model) = run(
        findings("packet.csv", "joined or invented"),
        &[r#"{"0":["still invented"]}"#],
        true,
    )
    .await;
    assert!(output.is_none() && approval.is_empty());
    assert_eq!(model.received.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn local_evidence_review_reuses_verified_citations_and_previews_the_exact_delivery() {
    let mut draft = findings("packet.csv", "North,before,200,12");
    draft["change"] = json!({"status":"confirmed","value":-4,"evidence":[
        {"source":"packet.csv","quote":"North,after,200,8"}]});
    draft["pending"] = json!({"status":"confirmed","value":null,"evidence":[
        {"source":"method.txt","quote":"cite measured results"}]});
    let mut expected = draft.clone();
    expected["change"]["evidence"]
        .as_array_mut()
        .unwrap()
        .push(draft["count"]["evidence"][0].clone());
    expected["pending"]["status"] = json!("not_verified");
    let review = r#"{"addEvidence":{"change":[2]},"markNotVerified":["pending"]}"#;
    for approved in [true, false] {
        let (output, approvals, model) = run(draft.clone(), &[review], approved).await;
        assert_eq!(output, approved.then(|| expected.clone()));
        assert_eq!(approvals.len(), 1);
        assert!(approvals[0].contains("not_verified"));
        let calls = model.received.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert!(
            calls[1]
                .system
                .as_deref()
                .unwrap()
                .contains("Jeeves evidence coverage")
        );
        let packet: serde_json::Value = serde_json::from_str(&calls[1].messages[0].text()).unwrap();
        assert!(packet["findings"]["count"].get("evidence").is_none());
        assert_eq!(packet["citations"][2]["quote"], "North,before,200,12");
        assert_eq!(calls[1].reasoning, jeeves_provider::Reasoning::Direct);
        assert_eq!(calls[0].reasoning, jeeves_provider::Reasoning::ModelDefault);
        assert!(!calls[1].messages[0].text().contains("South,before,150,9"));
    }
    let mut already_marked = draft.clone();
    already_marked["pending"]["status"] = json!("not_verified");
    let (output, _, _) = run(already_marked, &[review], true).await;
    assert_eq!(output, Some(expected.clone()));
    let invalid = r#"{"addEvidence":{"change":[19]},"markNotVerified":["pending"]}"#;
    let (output, approvals, _) = run(draft.clone(), &[invalid], true).await;
    assert_eq!(output, Some(draft));
    assert_eq!(approvals.len(), 1);
}
