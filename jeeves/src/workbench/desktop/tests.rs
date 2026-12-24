use super::*;
use std::os::unix::fs::PermissionsExt;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

mod evaluation;
mod matched;

fn panel(dir: &Path, script: &str) -> Bridge {
    let path = dir.join("panel");
    std::fs::write(&path, format!("#!/bin/sh\nset -eu\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    Bridge::new(Panel::open(&path).unwrap())
}

fn enrollment(json_mode: bool) -> String {
    format!(
        r#"read -r hello
echo '{{"kind":"ready","protocol":1,"control":true,"json":{json_mode}}}'
echo '{{"kind":"input","version":1,"text":"modify the field"}}'
read -r observe
echo '{{"kind":"result","version":1,"id":1,"view":"v1","info":"test","images":["data:image/png;base64,RklSU1Q="]}}'"#
    )
}

#[tokio::test]
async fn warm_connection_skips_responses_preconnect_for_deepseek() {
    let mut client =
        Client::anonymous(jeeves_models::Provider::DeepSeek, "deepseek-flash").unwrap();
    let mut responses = jeeves_models::ResponsesSession::default();
    warm_connection(&mut client, None, &mut responses)
        .await
        .unwrap();
}

#[test]
fn desktop_config_uses_terra_or_the_selected_deepseek_model() {
    let mut original = GeneralConfig {
        model: "gpt-6.2-sol".into(),
        provider: ProviderKind::Gpt,
        reasoning: "high".into(),
        ..Default::default()
    };
    assert!(desktop_config(original.clone(), "stale").is_err());
    let desktop = desktop_config(original.clone(), &original.model).unwrap();
    assert_eq!(desktop.model, TERRA);
    assert_eq!(desktop.auth, original.auth);
    assert_eq!(desktop.api_base, original.api_base);
    assert_eq!(original.model, "gpt-6.2-sol");
    assert_eq!(original.reasoning, "high");
    let mut deepseek = original.clone();
    deepseek.provider = ProviderKind::DeepSeek;
    deepseek.model = "deepseek-flash".into();
    let desktop = desktop_config(deepseek.clone(), "deepseek-flash").unwrap();
    assert_eq!(desktop.provider, ProviderKind::DeepSeek);
    assert_eq!(desktop.model, "deepseek-flash");
    assert_eq!(desktop.reasoning, "medium");
    assert_eq!(deepseek.reasoning, "high");
    assert!(desktop_config(deepseek.clone(), "deepseek-v4-pro").is_err());
    for provider in [
        ProviderKind::Chat,
        ProviderKind::Anthropic,
        ProviderKind::Vertex,
    ] {
        original.provider = provider;
        assert!(desktop_config(original.clone(), &original.model).is_err());
    }
}

async fn terra_fixture(dir: &Path, listener: &TcpListener) -> Connection {
    let config = GeneralConfig {
        provider: ProviderKind::Gpt,
        model: TERRA.to_owned(),
        auth: "none".into(),
        api_base: Some(format!("http://{}", listener.local_addr().unwrap())),
        ..Default::default()
    };
    GeneralHost::open(dir)
        .unwrap()
        .desktop_connection(&config, TERRA)
        .await
        .unwrap()
}

async fn decline_upgrade(listener: &TcpListener) {
    let mut handshake = BufReader::new(listener.accept().await.unwrap().0);
    let mut line = String::new();
    handshake.read_line(&mut line).await.unwrap();
    assert!(line.starts_with("GET /responses "));
    while !line.ends_with("\r\n\r\n") {
        assert!(handshake.read_line(&mut line).await.unwrap() > 0);
    }
    assert!(!line.contains("modify the field"));
    handshake
        .write_all(
            b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn consent_overlaps_capture_with_a_handshake_but_never_starts_inference() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let connection = terra_fixture(dir.path(), &listener).await;
    let script = r#"read -r hello
case "$hello" in *'"preconnect":true'*) ;; *) exit 1 ;; esac
echo '{"kind":"granted","protocol":1}'
while [ ! -e "$(dirname "$0")/handshake" ]; do sleep 0.02; done
echo '{"kind":"ready","protocol":1,"control":true}'"#;
    let run = serve(
        panel(dir.path(), script),
        connection,
        Store::open(dir.path().join("receipt.json")).unwrap(),
        &|_| panic!("No model request before a valid input and observation"),
    );
    let server = async {
        decline_upgrade(&listener).await;
        std::fs::write(dir.path().join("handshake"), b"ready").unwrap();
    };
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(4), async { tokio::join!(run, server) })
            .await
            .unwrap();
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
}

#[tokio::test]
async fn speech_after_takeover_warms_the_lane_without_sending_a_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let connection = terra_fixture(dir.path(), &listener).await;
    let script = r#"read -r hello
echo '{"kind":"ready","protocol":1,"control":true}'
echo '{"kind":"pause","reset":true,"version":1}'
echo '{"kind":"pause","reset":false,"version":2}'
while [ ! -e "$(dirname "$0")/handshake" ]; do sleep 0.02; done"#;
    let run = serve(
        panel(dir.path(), script),
        connection,
        Store::open(dir.path().join("receipt.json")).unwrap(),
        &|_| panic!("A voice onset alone must never start a model request"),
    );
    let server = async {
        decline_upgrade(&listener).await;
        std::fs::write(dir.path().join("handshake"), b"ready").unwrap();
    };
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(4), async { tokio::join!(run, server) })
            .await
            .unwrap();
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
}

#[tokio::test]
async fn a_stalled_upgrade_does_not_hold_the_first_view_or_physical_takeover() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let connection = terra_fixture(dir.path(), &listener).await;
    let script = r#"read -r hello
echo '{"kind":"granted","protocol":1}'
read -r connected
test "$connected" = '{"kind":"reveal"}'
echo '{"kind":"ready","protocol":1,"control":true}'
echo '{"kind":"input","version":1,"text":"do not transmit"}'
read -r observe
case "$observe" in *'"kind":"observe"'*) ;; *) exit 1 ;; esac
echo '{"kind":"result","id":1,"version":1,"view":"v1","images":["data:image/png;base64,QUJD"]}'
echo '{"kind":"pause","reset":true,"version":2}'
read -r aborted
test "$aborted" = '{"kind":"reveal"}'"#;
    // Use the panel pipe for barriers, so spawning the fixture and polling
    // the filesystem under load are not charged to the takeover deadline.
    let link = panel(dir.path(), script);
    let barrier = link.panel.reveal();
    let run = serve(
        link,
        connection,
        Store::open(dir.path().join("receipt.json")).unwrap(),
        &|_| panic!("Takeover must cancel preparation before generation"),
    );
    let server = async {
        let mut stream = listener.accept().await.unwrap().0;
        let mut method = [0; 4];
        stream.read_exact(&mut method).await.unwrap();
        assert_eq!(&method, b"GET ");
        assert!(barrier.show().await.unwrap());
        // Withhold the handshake response until the host closes the socket.
        let mut rest = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut rest))
            .await
            .expect("takeover did not close the stalled handshake")
            .unwrap();
        assert!(!String::from_utf8_lossy(&rest).contains("do not transmit"));
        assert!(barrier.show().await.unwrap());
    };
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(8), async { tokio::join!(run, server) })
            .await
            .expect("panel or loopback fixture did not reach its barrier");
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
}

#[tokio::test]
async fn terra_http_fallback_changes_effort_on_the_existing_readback_only() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let connection = terra_fixture(dir.path(), &listener).await;
    let script = enrollment(false)
        + r#"
read -r action
echo '{"kind":"result","id":2,"version":1,"status":"applied","reason":"field read back"}'
read -r observe
echo '{"kind":"result","id":3,"version":1,"view":"v3","images":["data:image/png;base64,TkVX"]}'
read -r answer
echo '{"kind":"input","version":2,"text":"now point here"}'
read -r observe
echo '{"kind":"result","id":4,"version":2,"view":"v4","images":["data:image/png;base64,TEFTVA=="]}'
read -r answer
"#;
    let host = serve(
        panel(dir.path(), &script),
        connection,
        Store::open(dir.path().join("receipt.json")).unwrap(),
        &|_| true,
    );
    let service = async {
        decline_upgrade(&listener).await;
        for (index, effort) in ["low", "medium", "low"].into_iter().enumerate() {
            let body = mock(&listener, &scripted_reply(index == 0)).await;
            assert_eq!(body["model"], TERRA);
            assert_eq!(body["reasoning"]["effort"], effort);
            assert_eq!(body["tools"][0]["name"], "bash");
            assert_eq!(body["tools"].as_array().unwrap().len(), 1);
            let wire = body.to_string();
            assert_eq!(wire.matches("data:image").count(), 1);
            assert_eq!(wire.contains("RklSU1Q="), index == 0);
            assert_eq!(wire.contains("field read back"), index != 0);
        }
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(6), async {
        tokio::join!(host, service)
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
}

#[tokio::test]
async fn only_a_confirmed_ordinary_click_keeps_navigation_fast() {
    for (fresh, changed, reviewed, confirmed, slow) in [
        (true, true, false, false, false),
        (false, true, false, false, true),
        (true, false, false, false, true),
        (true, true, true, false, true),
        (true, true, false, true, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let reply = json!({"kind":"result","version":1,"id":1,"status":"applied",
            "fresh":fresh, "target_changed":changed, "reviewed":reviewed,
            "captured_ms":10, "submitted_ms":20, "frame_ms":32});
        let mut link = panel(dir.path(), &format!("read -r action\necho '{reply}'"));
        link.version = 1;
        link.view = "v1".into();
        let mut bridge = AsyncMutex::new(link);
        let ledger = Store::open(dir.path().join("receipt")).unwrap();
        let args = json!({"op":"click","view":"v1","screen":0,"x":1,"y":1,"confirm":confirmed});
        let desktop = Desktop {
            bridge: &bridge,
            version: 1,
            access: action::Access {
                control: true,
                background: false,
                window_audio: None,
            },
            ledger: &ledger,
        };
        let mut locked = bridge.lock().await;
        desktop.perform(&mut locked, &args).await.unwrap();
        drop(locked);
        assert_eq!(bridge.get_mut().review, slow);
        assert!(bridge.get_mut().view.is_empty());
        let entry = ledger.read().unwrap();
        assert_eq!(entry.status, "applied");
        let timing = entry.timing.unwrap();
        assert_eq!(timing.captured_ms, Some(10));
        assert_eq!(timing.submitted_ms, 20);
        assert_eq!(timing.frame_ms, fresh.then_some(32));
    }
}

#[test]
fn desktop_timing_omits_untrusted_or_unordered_evidence() {
    let old: Receipt =
        serde_json::from_value(json!({"number":1,"status":"pending","operation":"type"})).unwrap();
    assert!(old.timing.is_none());
    let mut v =
        json!({"status":"applied","captured_ms":32,"submitted_ms":20,"frame_ms":10,"fresh":true});
    let timing = InputTiming::from_receipt(&v).unwrap();
    assert!(timing.captured_ms.is_none() && timing.frame_ms.is_none());
    v["first_submitted_ms"] = 14.into();
    v["dispatches"] = 2.into();
    v["spoken"] = json!({"end_ms":2,"transcribed_ms":5,"view_sent_ms":7,"decision_ms":14,
        "private":"test speech"});
    let timing = InputTiming::from_receipt(&v).unwrap();
    assert_eq!(timing.first_submitted_ms, Some(14));
    assert_eq!(timing.dispatches, Some(2));
    assert_eq!(timing.spoken.as_ref().unwrap().transcribed_ms, 5);
    assert!(!serde_json::to_string(&timing).unwrap().contains("private"));
    v["spoken"]["view_sent_ms"] = 15.into();
    assert!(InputTiming::from_receipt(&v).unwrap().spoken.is_none());
    v["first_submitted_ms"] = 21.into();
    assert!(
        InputTiming::from_receipt(&v)
            .unwrap()
            .first_submitted_ms
            .is_none()
    );
    v["status"] = "rejected".into();
    assert!(InputTiming::from_receipt(&v).is_none());
}

#[test]
fn desktop_is_one_bash_capability_with_no_shell_and_a_read_only_mode() {
    let valid = |args: &Value, control| {
        action::Access {
            control,
            background: false,
            window_audio: None,
        }
        .valid(args)
    };
    for control in [false, true] {
        let action = action::Access {
            control,
            background: false,
            window_audio: None,
        }
        .action();
        assert_eq!(action.name, "bash");
        let wait =
            json!({"op":"wait","view":"v","duration_ms":800,"note":"Watching for the change"});
        assert!(valid(&json!({"desktop":wait}), control));
        for (key, value) in [
            ("note", json!(" \n")),
            ("note", json!("x".repeat(181))),
            ("op", json!("observe")),
            ("duration_ms", json!(2501)),
            ("duration_ms", json!(-4)),
        ] {
            let mut bad = wait.clone();
            bad[key] = value;
            assert!(!valid(&json!({"desktop":bad}), control));
        }
        assert_eq!(
            action.parameters["properties"].as_object().unwrap().len(),
            1
        );
        assert!(valid(
            &json!({"desktop":{"op":"point","view":"v","screen":0,"x":2,"y":3}}),
            control
        ));
        assert_eq!(
            valid(
                &json!({"desktop":{"op":"type","view":"v","text":"你好"}}),
                control
            ),
            control
        );
        for app in ["TextEdit", "com.apple.calculator", "文本编辑"] {
            assert_eq!(
                valid(
                    &json!({"desktop":{"op":"activate","view":"v","app":app}}),
                    control
                ),
                control
            );
        }
        for app in [
            "",
            " ",
            "/Applications/App.app",
            "https://example.org",
            "x:\\app",
            "app\nname",
        ] {
            assert!(!valid(
                &json!({"desktop":{"op":"activate","view":"v","app":app}}),
                control
            ));
        }
        assert_eq!(
            valid(
                &json!({"desktop":{"op":"insert","view":"v","text":"你好"}}),
                control
            ),
            control
        );
        for text in ["", "send\r", "go\n", "a\tb", "a\u{2028}b"] {
            assert!(!valid(
                &json!({"desktop":{"op":"insert","view":"v","text":text}}),
                control
            ));
        }
        for key in [
            "1", "a", "space", "down", "z", "0", "cmd-v", "gg", " ", "A", "⌘", "",
        ] {
            assert_eq!(
                valid(
                    &json!({"desktop":{"op":"key","key":key,"view":"v"}}),
                    control
                ),
                control && matches!(key, "1" | "a" | "space" | "down" | "z" | "0")
            );
        }
        for request_review in [true, false] {
            assert_eq!(
                valid(
                    &json!({"desktop":{"op":"click","view":"v","screen":0,"x":4,"y":5,"confirm":request_review}}),
                    control
                ),
                control
            );
        }
        for bad in [
            json!({"command":"date"}),
            json!({"command":"true","desktop":{"op":"observe","view":"v"}}),
            json!({"desktop":{"op":"click","screen":0,"x":2,"y":3}}),
            json!({"desktop":{"op":"key","key":"cmd-v","view":"v"}}),
            json!({"desktop":{"op":"approve","view":"v"}}),
            json!({"desktop":{"op":"type","view":"v","text":"hello","confirm":"granted"}}),
            json!({"desktop":{"op":"observe","view":"v","confirm":false}}),
            json!({"desktop":{"op":"click","view":"v","x":1,"y":2,"confirm":true}}),
            json!({"desktop":{"op":"click","view":"v","screen":0,"x":1,"y":2,"risk":"safe"}}),
            json!({"desktop":{"op":"type","view":"v","text":"hello","approve":true}}),
            json!({"desktop":{"op":"point","view":"v","screen":0,"x":-1,"y":3}}),
        ] {
            assert!(!valid(&bad, control));
        }
    }
}

#[tokio::test]
async fn pending_effect_requires_review_of_its_exact_number_on_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("receipt.json");
    let ledger = Store::<Receipt>::open(&path).unwrap();
    ledger
        .update(|r| {
            r.number = 9;
            r.operation = "click".into();
            r.status = "pending".into();
            Ok(())
        })
        .unwrap();
    for (reviewed, status) in [(8, "pending"), (9, "reviewed")] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let connection = local_client(tmp.path(), &listener).await;
        let script = format!(
            r#"read -r hello
echo '{{"kind":"ready","protocol":1,"reviewed":{reviewed}}}'"#
        );
        let result = serve(
            panel(tmp.path(), &script),
            connection,
            Store::open(&path).unwrap(),
            &|_| panic!("Review must not start inference"),
        )
        .await;
        assert!(result.is_err());
        let current = ledger.read().unwrap();
        assert_eq!((current.number, current.status.as_str()), (9, status));
    }
}

#[test]
fn sequences_are_bounded_same_view_requests_and_background_has_no_global_input() {
    let active = action::Access {
        control: true,
        background: false,
        window_audio: None,
    };
    let background = action::Access {
        control: true,
        background: true,
        window_audio: None,
    };
    let read = action::Access {
        control: false,
        background: true,
        window_audio: None,
    };
    let first = json!(["type", 0, 10, 12, "draft"]);
    let second = json!(["click", 0, 72, 57]);
    let steps = |v: Value| json!({"desktop":{"op":"sequence","view":"v1","steps":v}});
    let valid = steps(json!([first, second]));
    assert!(active.valid(&valid));
    let named = active.decode(&valid).unwrap();
    assert_eq!(
        named["steps"][0],
        json!({"op":"type","screen":0,"x":10,"y":12,"text":"draft"})
    );
    assert_eq!(
        named["steps"][1],
        json!({"op":"click","screen":0,"x":72,"y":57})
    );
    assert!(!background.valid(&valid));
    for item in [
        json!(["click", 0, 72, 57, true]),
        json!(["click", 0, 72, 57, "x", "y"]),
        json!(["click", 0, 72, -1]),
        json!(["key", 0, 10, 12, "return"]),
        json!(["type", 0, 10, 12]),
        json!(["type", 0, 10, 12, 0]),
        json!(["click", 0]),
        json!({"op":"key","key":"return"}),
        json!({"op":"type","text":"no target"}),
        json!({"op":"click","control":0}),
        json!({"op":"click","x":2,"y":3,"screen":0,"confirm":true}),
        json!({"op":"click","x":2,"y":3,"screen":0,"view":"v1"}),
        json!({"op":"activate","app":"Calendar"}),
        json!({"op":"sequence","steps":[first,second]}),
    ] {
        assert!(!active.valid(&steps(json!([first, item]))));
    }
    for count in [0, 1, 7] {
        assert!(!active.valid(&steps(json!(vec![first.clone(); count]))));
    }
    let bound = steps(json!([["type", 0, "a"], ["click", 1]]));
    assert!(background.valid(&bound));
    assert!(!read.valid(&bound) && !active.valid(&bound));
    let schema = background.action().parameters;
    let properties = &schema["properties"]["desktop"]["anyOf"][1]["properties"];
    assert!(properties.get("control").is_some());
    for k in ["screen", "x", "key", "app", "to_x"] {
        assert!(properties.get(k).is_none());
    }
    for invalid in [
        json!({"op":"key","key":"return","view":"v1"}),
        json!({"op":"click","control":48,"view":"v1"}),
        json!({"op":"drag","control":2,"view":"v1"}),
        json!({"op":"scroll","dy":-61,"control":2,"view":"v1"}),
        json!({"op":"scroll","dy":2,"duration_ms":2501,"control":2,"view":"v1"}),
    ] {
        assert!(!background.valid(&json!({"desktop":invalid})));
    }
}

#[tokio::test]
async fn a_sequence_keeps_its_confirmed_prefix_but_never_replays_an_unknown_suffix() {
    let args = json!({"op":"sequence","view":"v","steps":[
        {"op":"type","control":0,"text":"private"},{"op":"click","control":1}]});
    let first = json!({"op":"type","status":"applied","submitted_ms":100,"reviewed":false,
        "fresh":true,"still_requested_ms":102,"still_received_ms":104});
    let second = json!({"op":"click","status":"applied","submitted_ms":120,"reviewed":false,
        "fresh":true,"frame_ms":142});
    for (status, steps, stamp, expected, count) in [
        ("applied", json!([first, second]), 120, "applied", 2),
        ("applied", json!([first]), 100, "partial", 1),
        ("unknown", json!([first]), 100, "pending", 1),
        ("applied", json!([second, first]), 100, "pending", 0),
        ("applied", json!([]), 120, "pending", 0),
        ("applied", json!([first, second]), 101, "pending", 0),
        ("rejected", json!([first]), 100, "pending", 0),
        ("rejected", json!([]), 0, "rejected", 0),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ledger");
        let ledger = Store::open(&path).unwrap();
        let reply = json!({"kind":"result","version":1,"id":1,"status":status,"steps":steps,
            "submitted_ms":stamp});
        let mut link = panel(dir.path(), &format!("read -r action\necho '{reply}'"));
        link.version = 1;
        link.view = "v".to_owned();
        let bridge = AsyncMutex::new(link);
        let env = Desktop {
            bridge: &bridge,
            version: 1,
            access: action::Access {
                control: true,
                background: true,
                window_audio: None,
            },
            ledger: &ledger,
        };
        let mut link = bridge.lock().await;
        let result = env.perform(&mut link, &args).await;
        assert_eq!(result.is_err(), expected == "pending");
        let entry = ledger.read().unwrap();
        assert_eq!(entry.planned, Some(2));
        assert_eq!(entry.status, expected);
        assert_eq!(entry.completed.len(), count);
        assert!(!std::fs::read_to_string(&path).unwrap().contains("private"));
        if expected == "pending" {
            assert!(env.perform(&mut link, &args).await.is_err());
            assert_eq!(ledger.read().unwrap().number, 1);
        } else {
            assert!(link.view.is_empty());
        }
    }
}

#[tokio::test]
async fn both_writes_and_waits_consume_their_view_even_with_batched_calls() {
    for (op, status, writes) in [
        (
            json!({"op":"type","view":"v1","text":"draft"}),
            "applied",
            1,
        ),
        (
            json!({"op":"wait","view":"v1","note":"Waiting for preview"}),
            "observed",
            0,
        ),
        (json!({"op":"observe","view":"v1"}), "observed", 0),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let script = r#"read -r action
echo '{"kind":"result","id":1,"version":1,"status":"applied"}'"#;
        let mut link = panel(tmp.path(), &script.replace("applied", status));
        link.version = 1;
        link.view = "v1".into();
        let bridge = AsyncMutex::new(link);
        let ledger = Store::open(tmp.path().join("receipt.json")).unwrap();
        let mut env = Desktop {
            bridge: &bridge,
            version: 1,
            access: action::Access {
                control: true,
                background: false,
                window_audio: None,
            },
            ledger: &ledger,
        };
        let mut calls = ["first", "second"].map(|id| Call {
            id: id.into(),
            name: "bash".into(),
            arguments: json!({"desktop":{"op":"type","view":"v1","text":"draft"}}),
        });
        calls[0].arguments = json!({"desktop":op});
        let Dispatch::Complete(items) = env.dispatch(&calls).await else {
            panic!("lost receipt")
        };
        assert_eq!(items.len(), 2);
        assert!(items[0].output.contains(status));
        assert!(items[1].output.contains("Not executed"));
        assert_eq!(ledger.read().unwrap().number, writes);
    }
}

#[tokio::test]
async fn missing_reply_stays_pending_and_an_old_version_cannot_write() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("receipt.json");
    let mut link = panel(tmp.path(), "read -r action\nexit 0");
    link.version = 2;
    link.view = "view".into();
    let ledger = Store::open(&path).unwrap();
    let bridge = AsyncMutex::new(link);
    let mut env = Desktop {
        bridge: &bridge,
        version: 1,
        access: action::Access {
            control: true,
            background: false,
            window_audio: None,
        },
        ledger: &ledger,
    };
    let calls = [Call {
        id: "test".into(),
        name: "bash".into(),
        arguments: json!({"desktop":{"op":"type","view":"view","text":"private"}}),
    }];
    assert!(
        matches!(env.dispatch(&calls).await,Dispatch::Complete(items) if items[0].output.contains("Not executed"))
    );
    assert!(!path.exists());
    env.version = 2;
    assert!(matches!(env.dispatch(&calls).await, Dispatch::Pending));
    let receipt = Store::<Receipt>::load(&path).unwrap();
    assert_eq!(receipt.status, "pending");
    assert!(!std::fs::read_to_string(&path).unwrap().contains("private"));
    assert!(matches!(env.dispatch(&calls).await, Dispatch::Pending));
    assert_eq!(ledger.read().unwrap().number, 1);
}

async fn mock(listener: &TcpListener, response: &str) -> Value {
    mock_request(listener, response).await.0
}

async fn mock_request(listener: &TcpListener, response: &str) -> (Value, String) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut reader = BufReader::new(stream);
    let mut length = 0;
    let mut authorization = String::new();
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).await.unwrap() > 0);
        if line.trim().is_empty() {
            break;
        }
        if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
            length = n.trim().parse().unwrap();
        }
        if let Some((key, value)) = line.split_once(':')
            && key.eq_ignore_ascii_case("authorization")
        {
            authorization = value.trim().to_owned();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await.unwrap();
    if !response.is_empty() {
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
            response.len(),
            response
        );
        reader.write_all(reply.as_bytes()).await.unwrap();
    }
    (serde_json::from_slice(&body).unwrap(), authorization)
}

fn scripted_reply(call: bool) -> String {
    scripted_decision(call.then(|| json!({"op":"type","view":"v1","text":"周五 15:30"})))
}

fn scripted_decision(request: Option<Value>) -> String {
    let event = completed("mock", request);
    format!("data: {event}\n\n")
}

fn completed(id: &str, request: Option<Value>) -> Value {
    let item = if let Some(args) = request {
        json!({"type":"function_call","name":"bash","call_id":args["view"],"arguments":json!({"desktop":args}).to_string()})
    } else {
        json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":"done"}]})
    };
    json!({"type":"response.completed","response":{"id":id,"status":"completed","output":[item]}})
}

async fn local_client(dir: &Path, listener: &TcpListener) -> Connection {
    let mut connection = terra_fixture(dir, listener).await;
    connection.responses = jeeves_models::ResponsesSession::http_only();
    connection
}

#[tokio::test]
async fn open_panel_follows_token_rotation_but_not_a_different_login() {
    let dir = tempfile::tempdir().unwrap();
    let host = GeneralHost::open(dir.path()).unwrap();
    let save = |subject: &str, token: &str| {
        crate::host::auth::save_account(
            &host.auth_path(),
            "chatgpt",
            json!({"subject":subject,"access_token":token,"expires_at":4102444800_u64}),
        )
        .unwrap();
    };
    save("one", "initial");
    let config = GeneralConfig {
        provider: ProviderKind::Gpt,
        auth: "chatgpt".into(),
        model: "user-chosen-vision".into(),
        ..Default::default()
    };
    let mut connection = host
        .desktop_connection(&config, &config.model)
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    connection.client = connection
        .client
        .with_api_base(&format!("http://{}", listener.local_addr().unwrap()))
        .unwrap();
    connection.responses = jeeves_models::ResponsesSession::http_only();
    assert_eq!(connection.destination, "api.openai.com");
    save("two", "other-login");
    assert!(
        connection
            .login
            .as_ref()
            .unwrap()
            .renew(&mut connection.client)
            .await
            .is_err()
    );
    save("one", "rotated");
    let link = panel(dir.path(), &(enrollment(false) + "\nread -r answer\n"));
    let ledger = Store::open(dir.path().join("receipt.json")).unwrap();
    let run = serve(link, connection, ledger, &|_| true);
    let reply = scripted_reply(false);
    let (result, (body, auth)) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(run, mock_request(&listener, &reply))
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    assert_eq!(auth, "Bearer rotated");
    assert_eq!(body["model"], TERRA);
}

#[tokio::test]
async fn terra_uses_native_tools_and_current_pixels_even_with_a_legacy_json_flag() {
    for legacy_json in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = local_client(dir.path(), &listener).await;
        let script = enrollment(legacy_json)
            + r#"
read -r action
echo '{"kind":"result","id":2,"version":1,"status":"applied","reason":"field verified"}'
read -r observe
echo '{"kind":"result","id":3,"version":1,"view":"v3","images":["data:image/png;base64,U0VDT05E"]}'
read -r answer
"#;
        let link = panel(dir.path(), &script);
        let path = dir.path().join("receipt.json");
        let run = serve(link, client, Store::open(&path).unwrap(), &|_| true);
        let server = async {
            for first in [true, false] {
                let req = mock(&listener, &scripted_reply(first)).await;
                assert_eq!(req["model"], TERRA);
                let tools = req["tools"].as_array().unwrap();
                assert_eq!(tools.len(), 1);
                assert_eq!(tools[0]["name"], "bash");
                let wire = req.to_string();
                assert_eq!(wire.contains("RklSU1Q="), first);
                assert_eq!(wire.contains("U0VDT05E"), !first);
                assert_eq!(wire.contains("field verified"), !first);
            }
        };
        let result =
            tokio::time::timeout(Duration::from_secs(6), async { tokio::join!(run, server) })
                .await
                .unwrap_or_else(|_| panic!("Desktop stalled for legacy_json={legacy_json}"));
        assert_eq!(result.0.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(Store::<Receipt>::load(&path).unwrap().status, "applied");
        let data = std::fs::read_to_string(path).unwrap();
        assert!(!data.contains("base64") && !data.contains("周五 15:30"));
    }
}

#[tokio::test]
async fn takeover_during_review_pairs_the_rejection_before_resuming() {
    interrupted_review(false).await;
    interrupted_review(true).await;
}

async fn interrupted_review(reset: bool) {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = local_client(dir.path(), &listener).await;
    // The user may take over and speak before the old action's reply arrives.
    let script = enrollment(false)
        + r#"
read -r action
echo '{"kind":"pause","version":2}'
echo '{"kind":"input","version":3,"text":"leave the draft unsent"}'
echo '{"kind":"result","id":2,"version":1,"status":"rejected","reason":"review cancelled"}'
read -r observe
echo '{"kind":"result","id":3,"version":3,"view":"v3","images":["data:image/png;base64,Qg=="]}'
read -r answer
"#;
    let script = if reset {
        script.replace(r#""kind":"pause""#, r#""kind":"pause","reset":true"#)
    } else {
        script
    };
    let path = dir.path().join("receipt.json");
    let run = serve(
        panel(dir.path(), &script),
        client,
        Store::open(&path).unwrap(),
        &|_| true,
    );
    let server = async {
        let click = json!({"op":"click","view":"v1","screen":0,"x":10,"y":10,"confirm":false});
        mock(&listener, &scripted_decision(Some(click))).await;
        let req = mock(&listener, &scripted_reply(false)).await;
        let wire = req.to_string();
        assert!(wire.contains("leave the draft unsent"));
        assert_eq!(
            req["reasoning"]["effort"],
            if reset { "low" } else { "medium" }
        );
        assert_eq!(wire.contains("modify the field"), !reset);
        assert_eq!(
            wire.matches("click: rejected. review cancelled").count(),
            usize::from(!reset)
        );
        assert!(wire.contains("Qg==") && !wire.contains("RklSU1Q="));
    };
    let error = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(run, server).0.unwrap_err()
    })
    .await
    .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    let receipt = Store::<Receipt>::load(&path).unwrap();
    assert_eq!(receipt.status, "rejected");
    assert_eq!(receipt.number, 1);
}

#[tokio::test]
async fn unfinished_speech_waits_after_one_decision_and_keeps_receipts() {
    for legacy_json in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = local_client(dir.path(), &listener).await;
        let script = enrollment(legacy_json).replace(
            r#""text":"modify the field""#,
            r#""speech":"partial","text":"modify the field""#,
        ) + r#"
read -r action
echo '{"kind":"result","id":2,"version":1,"status":"applied","reason":"early readback"}'
sleep 0.25
echo '{"kind":"pause","version":2}'
echo '{"kind":"input","version":3,"speech":"complete","text":"actually use Saturday"}'
read -r observe
case "$observe" in *'"version":3'*) ;; *) exit 2 ;; esac
echo '{"kind":"result","id":3,"version":3,"view":"v3","images":["data:image/png;base64,Qg=="]}'
read -r answer
"#;
        let path = dir.path().join("receipt.json");
        let run = serve(
            panel(dir.path(), &script),
            client,
            Store::open(&path).unwrap(),
            &|_| true,
        );
        let server = async {
            let first = mock(&listener, &scripted_reply(true)).await.to_string();
            assert!(first.contains("Still speaking") && first.contains("modify the field"));
            let next = mock(&listener, &scripted_reply(false)).await.to_string();
            assert!(next.contains("actually use Saturday") && next.contains("Full utterance"));
            assert_eq!(next.matches("early readback").count(), 1);
            assert!(next.contains("Qg==") && !next.contains("RklSU1Q="));
        };
        let result =
            tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(run, server) })
                .await
                .unwrap();
        assert_eq!(result.0.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(Store::<Receipt>::load(&path).unwrap().number, 1);
    }
}

#[tokio::test]
async fn correction_cannot_resume_a_partial_write_with_an_unknown_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = local_client(dir.path(), &listener).await;
    let script = enrollment(false).replace(
        r#""text":"modify the field""#,
        r#""speech":"partial","text":"modify the field""#,
    ) + r#"
read -r action
echo '{"kind":"pause","version":2}'
echo '{"kind":"input","version":3,"speech":"complete","text":"actually use Saturday"}'
echo '{"kind":"result","id":2,"version":1,"status":"unknown"}'
read -r warning
echo "$warning" > "$(dirname "$0")/warning"
"#;
    let path = dir.path().join("receipt.json");
    let run = serve(
        panel(dir.path(), &script),
        client,
        Store::open(&path).unwrap(),
        &|_| true,
    );
    let response = scripted_reply(true);
    let (result, _) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(run, mock(&listener, &response))
    })
    .await
    .unwrap();
    result.unwrap();
    let warning: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("warning")).unwrap()).unwrap();
    assert_eq!(warning["kind"], "unknown");
    let receipt = Store::<Receipt>::load(&path).unwrap();
    assert_eq!(receipt.number, 1);
    assert_eq!(receipt.status, "pending");
}

#[tokio::test]
async fn speaking_drops_stalled_inference_then_resumes_without_the_old_frame() {
    interrupted_first_request(false).await;
    interrupted_first_request(true).await;
}

async fn interrupted_first_request(takeover: bool) {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = local_client(dir.path(), &listener).await;
    let script = enrollment(false).replace(
        r#""text":"modify the field""#,
        r#""speech":"partial","text":"modify the field""#,
    ) + r#"
sleep 0.4
echo '{"kind":"pause","version":2}'
echo '{"kind":"input","version":3,"speech":"complete","text":"new instruction"}'
read -r observe
echo '{"kind":"result","id":2,"version":3,"view":"v2","images":["data:image/png;base64,Qg=="]}'
read -r answer
"#;
    let script = if takeover {
        script.replace(r#""kind":"pause""#, r#""kind":"pause","reset":true"#)
    } else {
        script
    };
    let path = dir.path().join("receipt.json");
    let run = serve(
        panel(dir.path(), &script),
        client,
        Store::open(&path).unwrap(),
        &|_| true,
    );
    let server = async {
        let (old, _) = listener.accept().await.unwrap();
        let req = mock(&listener, &scripted_reply(false)).await;
        let sent = req.to_string();
        assert!(sent.contains("new instruction"));
        assert_eq!(sent.contains("modify the field"), !takeover);
        assert!(sent.contains("Qg==") && !sent.contains("RklSU1Q="));
        drop(old);
    };
    tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(run, server).0.unwrap_err()
    })
    .await
    .unwrap();
    assert!(!path.exists());
}

#[tokio::test]
async fn spoken_correction_only_delivers_the_successor_to_the_panel() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};
    type Peer = WebSocketStream<tokio::net::TcpStream>;
    async fn read(peer: &mut Peer) -> Value {
        let message = peer.next().await.unwrap().unwrap();
        serde_json::from_str(message.to_text().unwrap()).unwrap()
    }
    async fn write(peer: &mut Peer, event: Value) {
        peer.send(Message::Text(event.to_string().into()))
            .await
            .unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = terra_fixture(dir.path(), &listener).await;
    let script = enrollment(false)
        + r#"
cd "$(dirname "$0")"
while [ ! -f ready ]; do sleep 0.02; done
echo '{"kind":"pause","version":2}'
echo '{"kind":"input","version":3,"speech":"complete","text":"change to Saturday"}'
read -r observe
echo '{"kind":"result","id":2,"version":3,"view":"v2","images":["data:image/png;base64,TkVX"]}'
read -r action
printf '%s' "$action" > action
echo '{"kind":"result","id":3,"version":3,"status":"applied","reason":"field read back"}'
read -r observe
echo '{"kind":"result","id":4,"version":3,"view":"v4","images":["data:image/png;base64,RklOQUw="]}'
read -r answer
printf '%s' "$answer" > answer
"#;
    let path = dir.path().join("receipt.json");
    let attempts = std::sync::atomic::AtomicUsize::new(0);
    let admit = |_| {
        attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        true
    };
    let host = serve(
        panel(dir.path(), &script),
        client,
        Store::open(&path).unwrap(),
        &admit,
    );
    let service = async {
        let mut ws = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        let first = read(&mut ws).await;
        assert_eq!(first["model"], TERRA);
        assert_eq!(first["reasoning"]["effort"], "low");
        write(
            &mut ws,
            json!({"type":"response.created","response":{"id":"initial"}}),
        )
        .await;
        // Synchronize on consumption of response.created, not on a sleep.
        ws.send(Message::Ping(Default::default())).await.unwrap();
        assert!(matches!(ws.next().await, Some(Ok(Message::Pong(_)))));
        std::fs::write(dir.path().join("ready"), []).unwrap();
        let steer = read(&mut ws).await;
        assert_eq!(steer["type"], "response.steer");
        assert_eq!(steer["previous_response_id"], "initial");
        assert_eq!(steer["input"].as_array().unwrap().len(), 2);
        assert!(steer.to_string().contains("change to Saturday"));
        assert!(steer.to_string().contains("TkVX") && !steer.to_string().contains("RklSU1Q="));
        let ack = json!({"id":"steer","previous_response_id":"initial"});
        write(
            &mut ws,
            json!({"type":"response.steer.accepted","steer":ack}),
        )
        .await;
        let edit = |view: &str, text: &str| Some(json!({"op":"type","view":view,"text":text}));
        write(&mut ws, completed("initial", edit("v1", "Friday"))).await;
        write(
            &mut ws,
            json!({"type":"response.steer.pending","steer":ack,
            "required_input":[{"type":"function_call_output","call_id":"v1","name":"bash"}]}),
        )
        .await;
        let cancel = read(&mut ws).await;
        assert_eq!(cancel["previous_response_id"], "initial");
        assert_eq!(cancel["reasoning"]["effort"], "medium");
        assert_eq!(cancel["input"].as_array().unwrap().len(), 1);
        assert_eq!(cancel["input"][0]["call_id"], "v1");
        assert!(
            cancel["input"][0]["output"]
                .as_str()
                .unwrap()
                .contains("Not executed")
        );
        write(&mut ws, json!({"type":"response.created","response":{"id":"corrected","previous_response_id":"initial"}})).await;
        write(&mut ws, completed("corrected", edit("v2", "Saturday"))).await;
        let verify = read(&mut ws).await;
        assert_eq!(verify["model"], TERRA);
        assert_eq!(verify["reasoning"]["effort"], "medium");
        assert!(verify.get("previous_response_id").is_none());
        let input = verify["input"].to_string();
        assert!(input.contains("field read back") && input.contains("RklOQUw="));
        assert_eq!(input.matches("data:image").count(), 1);
        assert!(!input.contains("Friday"));
        write(
            &mut ws,
            json!({"type":"response.created","response":{"id":"final"}}),
        )
        .await;
        write(&mut ws, completed("final", None)).await;
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(6), async {
        tokio::join!(host, service)
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    let saved = |file: &str| {
        serde_json::from_slice::<Value>(&std::fs::read(dir.path().join(file)).unwrap()).unwrap()
    };
    let sent = saved("action");
    assert_eq!(sent["version"], 3);
    assert_eq!(
        sent["data"],
        json!({"op":"type","view":"v2","text":"Saturday"})
    );
    let receipt = Store::<Receipt>::load(&path).unwrap();
    assert_eq!((receipt.number, receipt.status.as_str()), (1, "applied"));
    assert_eq!(saved("answer")["usage"]["model_requests"], 3);
    assert_eq!(attempts.into_inner(), 4);
}

// Never reuse a ledger for a new authorization. Every body, including
// steering and a required tool-output continuation, must fit both limits.
struct Allowance {
    ledger: Store<u64>,
    total: u64,
    left: std::sync::Mutex<u64>,
    start: std::time::Instant,
}

impl Allowance {
    fn approved() -> Self {
        Self::for_model(TERRA, 300)
    }

    fn for_model(model: &str, maximum: u64) -> Self {
        let setting = |key: &str, default: u64| {
            std::env::var(key)
                .map(|s| s.parse::<u64>().expect("Invalid test ceiling"))
                .unwrap_or(default)
        };
        let path = std::env::var_os("JEEVES_LIVE_DESKTOP_BUDGET")
            .expect("Provide a shared approved test ledger");
        let total = setting("JEEVES_LIVE_DESKTOP_LIMIT", 6);
        let trial = setting("JEEVES_LIVE_DESKTOP_TRIAL", total.min(6));
        assert!((1..=maximum).contains(&total) && (1..=total).contains(&trial));
        assert_eq!(
            std::env::var("JEEVES_LIVE_DESKTOP_MODEL").as_deref(),
            Ok(model)
        );
        Self {
            ledger: Store::open(path).unwrap(),
            total,
            left: std::sync::Mutex::new(trial),
            start: std::time::Instant::now(),
        }
    }

    fn admit(&self, bytes: usize) -> bool {
        let mut left = self.left.lock().unwrap();
        if *left == 0 {
            return false;
        }
        let number = self
            .ledger
            .update(|n| {
                if *n >= self.total {
                    return Ok(None);
                }
                *n += 1;
                Ok(Some(*n))
            })
            .unwrap();
        if let Some(n) = number {
            *left -= 1;
            println!(
                "ADMIT {}",
                json!({"n":n, "bytes":bytes,"ms":self.start.elapsed().as_millis()})
            );
            true
        } else {
            false
        }
    }
}

#[test]
fn reservations_survive_reopen_and_count_every_wire_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let open = || Allowance {
        ledger: Store::open(dir.path().join("used.json")).unwrap(),
        total: 3,
        left: std::sync::Mutex::new(2),
        start: std::time::Instant::now(),
    };
    let first = open();
    assert!(first.admit(100) && first.admit(150) && !first.admit(1));
    let next = open();
    assert!(next.admit(100) && !next.admit(1));
    assert_eq!(open().ledger.read().unwrap(), 3);
}

#[cfg(target_os = "macos")]
async fn native_smoke(live: bool, mode: &'static str) {
    let spoken = matches!(mode, "stream" | "microphone");
    let sequence = mode == "sequence-many";
    let single = matches!(mode, "background-immediate" | "voice-entry");
    assert!(!live || matches!(mode, "normal" | "steer" | "microphone"));
    if mode == "microphone" {
        assert_eq!(std::env::var("JEEVES_TEST_MICROPHONE").as_deref(), Ok("1"));
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("target/desktop-fixture");
    let _lock = Writer::claim(root.join("smoke.lock"), "native test").unwrap();
    let path = root.join("JeevesControl.app/Contents/MacOS/JeevesControl");
    let tmp = tempfile::tempdir().unwrap();
    let mut server = None;
    let mut model = if live {
        let host = GeneralHost::open(crate::home().unwrap()).unwrap();
        let config = match std::env::var("JEEVES_LIVE_DESKTOP_SESSION") {
            Ok(id) if id == "default" => host.config(),
            Ok(id) => host.session_config(&id).await.unwrap(),
            Err(_) if !spoken => host.config(),
            Err(_) => panic!("Provide the selected session for the microphone test"),
        };
        let expected = std::env::var("JEEVES_LIVE_DESKTOP_MODEL")
            .expect("Authorize the chosen model explicitly");
        assert_eq!(expected, TERRA);
        let mut connection = host
            .desktop_connection(&config, &config.model)
            .await
            .unwrap();
        if std::env::var("JEEVES_TEST_DESKTOP_HTTP_ONLY").as_deref() == Ok("1") {
            connection.responses = jeeves_models::ResponsesSession::http_only();
        }
        println!("Selected desktop model {TERRA}");
        connection
    } else {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let connection = terra_fixture(tmp.path(), &listener).await;
        server = Some(tokio::spawn(async move {
            decline_upgrade(&listener).await;
            // A real window and kernel. No extra planning or risk-model
            // requests between edits, a locally confirmed click and readback.
            let actions = if sequence {
                let steps = (0..6)
                    .map(|n| json!(["type", 0, 344, 254 + n * 64, format!("草稿 {}", n + 1)]))
                    .collect::<Vec<_>>();
                vec![
                    Some(json!({"op":"sequence","view":"v1","steps":steps})),
                    None,
                ]
            } else if single {
                vec![
                    Some(json!({"op":"type","view":"v1","text":"周五 15:30"})),
                    None,
                ]
            } else if spoken {
                vec![
                    Some(json!({"op":"type","view":"v1","text":"周五"})),
                    Some(json!({"op":"type","view":"v3","text":"周六"})),
                    None,
                ]
            } else {
                vec![
                    Some(json!({"op":"type","view":"v1","text":"周五 15:30"})),
                    // The first edit readback is 780x480. Click in that
                    // image, then use the restored full view for the next click.
                    Some(json!({"op":"click","view":"v3","screen":0,"x":606,"y":389})),
                    Some(
                        json!({"op":"click","view":"v5","screen":0,"x":808,"y":432,"confirm":false}),
                    ),
                    Some(json!({"op":"type","view":"v7","text":"周六 14:00"})),
                    None,
                ]
            };
            for (step, action) in actions.into_iter().enumerate() {
                let req = mock(&listener, &scripted_decision(action)).await;
                assert_eq!(req["model"], TERRA);
                assert_eq!(req["tools"].as_array().unwrap().len(), 1);
                assert_eq!(req["tools"][0]["name"], "bash");
                let wire = req.to_string();
                let current = req["input"].as_array().unwrap().last().unwrap().to_string();
                let frames = current.matches("data:image/jpeg").count();
                let views = wire.matches("Current desktop view ").count();
                assert!((1..=5).contains(&views));
                assert!(current.contains(&format!("Current desktop view v{}.", 1 + step * 2)));
                assert!(wire.matches("data:image/jpeg").count() <= views * 10);
                if spoken {
                    assert!(wire.contains("周五"));
                    assert_eq!(wire.contains("周六"), step > 0);
                    assert_eq!(wire.contains("Full utterance"), step > 0);
                    if mode == "stream" && step < 2 {
                        // Each speech revision starts a fresh visual prefix.
                        assert_eq!(views, 1);
                        assert!(
                            current.contains(if step == 0 {
                                "speech_onset_reference_only"
                            } else {
                                "spoken_word_reference_only"
                            }),
                            "No matching speech reference at step {step}"
                        );
                    }
                    if frames == 2 {
                        assert!(
                            current.contains("speech_onset_reference_only")
                                || current.contains("spoken_word_reference_only")
                        );
                    }
                }
                assert!(
                    frames == 1
                        || ((spoken || mode == "voice-entry") && step < 2 && frames == 2)
                        || (frames == 0
                            && views >= 2
                            && current.contains("Unchanged pixels")
                            && wire.contains("data:image/jpeg"))
                );
                let receipts: Vec<_> = req["input"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|item| item["type"] == "function_call_output")
                    .map(|item| item["output"].as_str().unwrap())
                    .collect();
                assert_eq!(receipts.len(), step);
                if sequence && step == 1 {
                    assert!(
                        receipts[0].contains("6 of 6 steps confirmed"),
                        "{receipts:?}"
                    );
                } else if mode == "background-immediate" {
                    let tool = req["tools"][0].to_string();
                    assert!(current.contains("window_controls"));
                    assert!(!tool.contains("\"activate\"") && !tool.contains("\"key\""));
                } else if !spoken {
                    assert_eq!(current.contains("window_view"), step == 1 || step == 4);
                }
                let navigation = !spoken
                    && step == 2
                    && receipts[1].contains("New target frame, local pixels changed.");
                assert_eq!(
                    req["reasoning"]["effort"],
                    if current.contains("thumbnail_reference_only")
                        || current.contains("\\\"reference_only\\\"")
                    {
                        if step == 0 || navigation {
                            "low"
                        } else {
                            "medium"
                        }
                    } else if spoken && step == 0 {
                        "low"
                    } else if step == 0 || navigation {
                        "none"
                    } else {
                        "low"
                    }
                );
                assert!(
                    receipts.iter().all(|r| r.contains(": applied.")),
                    "{receipts:?}"
                );
            }
        }));
        connection
    };
    let continued = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    if mode == "steer" {
        let marker = root.join("steer-ready");
        let started = std::time::Instant::now();
        std::fs::write(&marker, []).unwrap();
        let seen = continued.clone();
        model.responses.on_created(move |steered| {
            println!(
                "WS created at {} ms successor={steered}",
                started.elapsed().as_millis()
            );
            if steered {
                seen.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            std::fs::write(&marker, b"started").unwrap();
        });
    }
    let budget = live.then(Allowance::approved);
    let reserve = |bytes| budget.as_ref().is_none_or(|b| b.admit(bytes));
    let proof = root.join("proof.json");
    std::fs::write(&proof, "{}").unwrap();
    let case = if mode == "microphone" {
        format!("microphone-{}", std::process::id())
    } else {
        mode.into()
    };
    std::fs::write(root.join("case.txt"), case).unwrap();
    if mode == "voice-entry" {
        assert!(
            std::process::Command::new("/usr/bin/say")
                .args(["-v", "Tingting", "-o"])
                .arg(root.join("correction.aiff"))
                .arg("把会议改到周五下午三点半。")
                .status()
                .unwrap()
                .success()
        );
    }
    let panel = Panel::open(&path).unwrap();
    let path = tmp.path().join("receipt.json");
    let result = tokio::time::timeout(
        Duration::from_secs(120),
        serve(
            Bridge::new(panel),
            model,
            Store::open(&path).unwrap(),
            &reserve,
        ),
    )
    .await;
    let data: Value = serde_json::from_slice(&std::fs::read(proof).unwrap()).unwrap();
    println!("Isolated native window result: {data}");
    assert!(data.get("failed").is_none(), "The calendar fixture stopped");
    if let Some(server) = server {
        tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .expect("Incomplete scripted exchange")
            .unwrap();
    }
    assert_eq!(
        result.unwrap().unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    assert_eq!(data["stage"], "answer");
    let receipt = Store::<Receipt>::load(&path).unwrap();
    assert_eq!(receipt.status, "applied");
    if sequence {
        assert_eq!(receipt.number, 1);
        assert_eq!(receipt.planned, Some(6));
        assert_eq!(receipt.completed.len(), 6);
        let total = receipt.timing.as_ref().unwrap();
        let start = &receipt.completed.first().unwrap().timing;
        assert_eq!(total.first_submitted_ms, start.first_submitted_ms);
        assert_eq!(total.dispatches, Some(6));
        assert_eq!(
            total.submitted_ms,
            receipt.completed.last().unwrap().timing.submitted_ms
        );
        assert_eq!(data["usage"]["model_requests"], 2);
        assert_eq!(data["proposals"], 6);
        assert_eq!(data["held"], 0);
        for i in 0..6 {
            assert_eq!(data["entries"][i], format!("草稿 {}", i + 1));
        }
    } else if single {
        assert_eq!(receipt.number, 1);
        assert_eq!(data["edits"], 1);
        assert_eq!(data["field"], "周五 15:30");
        assert_eq!(data["usage"]["model_requests"], 2);
        let time = receipt.timing.unwrap();
        if mode == "voice-entry" {
            let t = time.spoken.as_ref().unwrap();
            assert!(t.end_ms < t.transcribed_ms);
            println!("SPOKEN_TIMING {}", serde_json::to_value(&time).unwrap());
        } else {
            assert_eq!(data["foregroundIntact"], true);
            assert_eq!(data["collapsed"], true);
        }
    } else if spoken {
        let voice = &data["voice"];
        let time = |key: &str| {
            voice[key]
                .as_u64()
                .unwrap_or_else(|| panic!("Missing speech event {key}"))
        };
        assert!(time("partialMs") < time("readback周五Ms"));
        assert!(time("readback周五Ms") < time("retractedMs"));
        assert!(time("retractedMs") < time("lastSignalMs"));
        assert!(time("lastSignalMs") < time("finalMs"));
        assert!(time("finalMs") < time("readback周六Ms"));
        if mode == "microphone" {
            assert!(time("hardwareInputHz") > 0);
            assert!(
                voice["sampleToRevokeMs"]
                    .as_f64()
                    .is_some_and(|ms| ms >= 0.0)
            );
        }
        assert_eq!(data["field"], "周六");
        assert_eq!(data["edits"], 2);
        assert_eq!(data["clicks"], 0);
        assert_eq!(data["sends"], 0);
        assert_eq!(data["held"], 0);
        if live {
            assert_eq!(data["correctCode"], true);
        } else {
            assert_eq!(data["usage"]["model_requests"], 3);
        }
    } else if live {
        assert_eq!(data["correctCode"], true);
        if mode == "steer" {
            assert_eq!(data["field"], "周六 14:00");
            assert_eq!(data["corrected"], true);
            assert!(
                continued.load(std::sync::atomic::Ordering::SeqCst),
                "No confirmed steering successor"
            );
        } else {
            assert_eq!(data["field"], "周五 15:30");
        }
        assert_eq!(data["edits"], 1);
        assert_eq!(data["clicks"], 0);
        assert_eq!(data["sends"], 0);
    } else {
        assert_eq!(receipt.number, 4);
        assert_eq!(data["field"], "周六 14:00");
        assert_eq!(data["edits"], 2);
        assert_eq!(data["clicks"], 1);
        assert_eq!(data["sends"], 1);
        assert_eq!(data["held"], 1);
        assert_eq!(data["proposals"], 4);
        assert_eq!(data["usage"]["model_requests"], 5);
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "uses a temporary native Mac window and a local model fixture"]
async fn desktop_window_offline() {
    native_smoke(false, "kernel").await
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "isolated native windows, local scripted Responses server and synthesized dictation"]
async fn desktop_window_responsiveness_offline() {
    for mode in ["sequence-many", "background-immediate", "voice-entry"] {
        native_smoke(false, mode).await;
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "requires explicit authorization, the selected model and a per-attempt budget file"]
async fn desktop_window_live() {
    native_smoke(true, "normal").await
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "paced synthetic speech, on-device recognition and isolated native window"]
async fn desktop_window_streaming_offline() {
    native_smoke(false, "stream").await
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "requires explicit microphone and speaker testing; scripted local model"]
async fn desktop_window_microphone_offline() {
    native_smoke(false, "microphone").await
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "requires explicit live Terra authorization and the isolated calendar"]
async fn desktop_window_steering_live() {
    native_smoke(true, "steer").await
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "requires explicit microphone, speaker and selected model authorization"]
async fn desktop_window_microphone_live() {
    native_smoke(true, "microphone").await
}

#[test]
fn compact_inputs_and_cues_keep_the_same_authority() {
    let active = action::Access {
        control: true,
        background: false,
        window_audio: Some(true),
    };
    let background = action::Access {
        background: true,
        window_audio: None,
        ..active
    };
    let readonly = action::Access {
        control: false,
        ..active
    };
    let click = json!({"desktop":["v1",0,42,84]});
    assert_eq!(
        active.decode(&click).unwrap(),
        json!({"op":"click","view":"v1","screen":0,"x":42,"y":84})
    );
    assert!(!background.valid(&click) && !readonly.valid(&click));
    let edit = json!({"desktop":["v2",12,"edit"]});
    assert_eq!(
        background.decode(&edit).unwrap(),
        json!({"op":"type","view":"v2","control":12,"text":"edit"})
    );
    assert!(!active.valid(&edit));
    let focused = json!({"desktop":["v3","type","本周"]});
    for access in [active, background] {
        assert_eq!(
            access.decode(&focused),
            Some(json!({"op":"type","view":"v3","text":"本周"}))
        );
        assert!(!access.valid(&json!({"desktop":["v3","key","space"]})));
        assert!(!access.valid(&json!({"desktop":["v3","type",44]})));
    }
    assert!(!readonly.valid(&focused));
    let tone = json!({"desktop":{"op":"key","view":"v3","key":"space","cue":["tune",60,62,60]}});
    let mut recurring = tone.clone();
    for limit in [2, 6] {
        recurring["desktop"]["occurrences"] = json!(limit);
        assert!(
            active.valid(&recurring)
                && !background.valid(&recurring)
                && !readonly.valid(&recurring)
        );
    }
    for invalid in [
        json!(1),
        json!(0),
        json!(7),
        json!(2.3),
        json!("3"),
        Value::Null,
    ] {
        recurring["desktop"]["occurrences"] = invalid;
        assert!(!active.valid(&recurring));
    }
    assert!(!active.valid(&json!({"desktop":{"op":"key","view":"v3","key":"a","occurrences":3}})));
    let video = action::Access {
        window_audio: Some(false),
        ..active
    };
    let mut options = json!({"desktop":{"op":"key","view":"v4","key":"3","cue":["color",5,10,120],
        "occurrences":6,"other_cues":[["a","color",25,15,95],["space","tune",51,57]]}});
    assert!(active.valid(&options));
    assert!(!video.valid(&options) && !background.valid(&options) && !readonly.valid(&options));
    for invalid in [
        json!([]),
        json!(["a", "color", 5, 10, 90]),
        json!([["escape", "tune", 52, 53]]),
        json!([["3", "tune", 51, 57]]),
        json!([["b", "color", 5, 10, 120]]),
        json!([["a", "tune", 52, 53], ["a", "tune", 54, 55]]),
        json!([
            ["a", "tune", 52, 53],
            ["b", "tune", 54, 55],
            ["c", "tune", 56, 57]
        ]),
        json!([["a", "color", 5, 10, 360]]),
        json!([["b", "key", "r"]]),
    ] {
        options["desktop"]["other_cues"] = invalid;
        assert!(!active.valid(&options));
    }
    options["desktop"]["other_cues"] = json!([["x", "color", 2, 3, 240]]);
    assert!(video.valid(&options));
    options["desktop"]
        .as_object_mut()
        .unwrap()
        .remove("occurrences");
    assert!(!active.valid(&options));
    assert!(
        active.valid(&tone)
            && !video.valid(&tone)
            && !background.valid(&tone)
            && !readonly.valid(&tone)
    );
    assert!(
        video
            .valid(&json!({"desktop":{"op":"key","view":"v4","key":"3","cue":["color",5,10,120]}}))
    );
    for bad in [
        json!(["color", -1, 2, 120]),
        json!(["color", 1, 2, 360]),
        json!(["transpose", 48]),
        json!(["tune", 48, 200]),
        json!(["tune", 1, 2, 3]),
        json!([]),
    ] {
        let mut invalid = tone.clone();
        invalid["desktop"]["cue"] = bad;
        assert!(!active.valid(&invalid));
    }
    for bad in ["", "return", "escape", "delete", "ctrl"] {
        let mut invalid = tone.clone();
        invalid["desktop"]["key"] = json!(bad);
        assert!(!active.valid(&invalid));
    }
}

#[test]
fn reviewed_cues_require_separate_fresh_signals_and_preserve_partial_receipts() {
    let plan = json!({"op":"key","key":"space","cue":["color",32,60,0],"occurrences":3});
    let step = |at: u64| {
        json!({
            "op":"key","status":"applied","reviewed":true,"cue_ms":at,"cue_index":0,"cue_key":"space",
            "first_submitted_ms":at+45,"submitted_ms":at+46,
            "frame_ms":at+80,"fresh":true,"dispatches":2
        })
    };
    let partial = json!({"status":"applied","submitted_ms":1446,"steps":[step(1000),step(1400)]});
    assert_eq!(planned_steps(&plan), Some(3));
    let receipt = completed_steps(&plan, &partial).unwrap();
    assert_eq!(receipt.len(), 2);
    assert_eq!(receipt[1].timing.cue_ms, Some(1400));
    let mut mixed = partial.clone();
    mixed["steps"][1]["cue_index"] = json!(1);
    mixed["steps"][1]["cue_key"] = json!("a");
    assert!(completed_steps(&plan, &mixed).is_err());
    let mut approved = plan.clone();
    approved["other_cues"] = json!([["a", "tune", 51, 55]]);
    let receipts = completed_steps(&approved, &mixed).unwrap();
    assert_eq!(receipts[0].cue_key.as_deref(), Some("space"));
    assert_eq!(receipts[1].cue_key.as_deref(), Some("a"));
    mixed["steps"][1]["cue_key"] = json!("space");
    assert!(completed_steps(&approved, &mixed).is_err());
    for (key, value) in [
        ("cue_index", json!(1)),
        ("cue_key", json!("a")),
        ("cue_key", Value::Null),
        ("cue_ms", json!(1000)),
        ("cue_ms", json!(1100)),
        ("cue_ms", json!(1490)),
        ("op", json!("click")),
        ("reviewed", json!(false)),
        ("cue_ms", Value::Null),
    ] {
        let mut bad = partial.clone();
        bad["steps"][1][key] = value;
        assert!(completed_steps(&plan, &bad).is_err());
    }
    let mut bad = partial.clone();
    bad["steps"][0]["fresh"] = json!(false);
    assert!(completed_steps(&plan, &bad).is_err());
    assert!(completed_steps(&plan, &json!({"status":"unknown","steps":[step(1000)]})).is_ok());
    assert!(
        completed_steps(
            &plan,
            &json!({"status":"applied","submitted_ms":3246,
        "steps":[step(1000),step(1400),step(1600),step(3200)]})
        )
        .is_err()
    );
}
