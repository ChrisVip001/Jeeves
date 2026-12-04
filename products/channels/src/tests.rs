//! Unit tests for the Rust channel gateways, protocol codec, inbox, approvals and bridge.
use crate::approvals::{
    ApprovalAction, ApprovalAnswer, answer_line, approval_action_of, approval_card,
};
use crate::bridge::{JeevesBridge, MAIN_SESSION};
use crate::lark::api::service_id_of;
use crate::lark::strip_mention_keys;
use crate::lark::ws::{build_ack, build_ping, ping_interval_of};
use crate::lark_proto::{
    LarkFrame, LarkFrameHeader, METHOD_CONTROL, METHOD_DATA, decode_frame, encode_frame,
    header_value,
};
use crate::reports::{ChannelNotice, ReportDeps, TaskReporter};
use crate::shared::{
    Allowlist, ApprovalPromptInput, ApprovalPromptKind, ApprovalReply, Dedupe, approval_prompt,
    pairing_code, parse_approval_reply, source_key, split_message,
};
use anyhow::{Result, bail};
use jeeves_client::{BoxFuture, RpcCallError, RuntimeClient};
use jeeves_protocol::{
    ApprovalRequestedNotification, ServerNotification, TextDeltaNotification,
    TurnCompletedNotification, TurnMeta, methods,
};
use jeeves_state::channel_inbox::ChannelInbox;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

#[test]
fn allowlist_handles_empty_restricted_and_claim_modes() {
    let open = Allowlist::new(&[], false);
    assert!(!open.restricted());
    assert!(!open.claiming);
    assert!(open.allows("anyone"));

    let claiming = Allowlist::new(&[], true);
    assert!(claiming.claiming);
    assert!(!claiming.is_sole_member("ou_1"));

    let strict = Allowlist::new(&[" ou_1 ".into()], true);
    assert!(!strict.claiming);
    assert!(strict.restricted());
    assert!(strict.is_sole_member("ou_1"));
    assert!(strict.allows("ou_1"));
    assert!(!strict.allows("ou_2"));
}

#[test]
fn dedupe_claims_expires_and_evicts_oldest() {
    let mut dedupe = Dedupe::new(Duration::from_secs(10), 2);
    let t0 = Instant::now();
    assert!(dedupe.claim("a", t0));
    assert!(!dedupe.claim("a", t0 + Duration::from_secs(5)));
    assert!(dedupe.claim("b", t0 + Duration::from_secs(6)));
    assert!(dedupe.claim("c", t0 + Duration::from_secs(7)));
    assert!(dedupe.claim("a", t0 + Duration::from_secs(11)));
    assert_eq!(source_key("lark", "m1"), "lark:m1");
}

#[test]
fn approval_prompts_and_reply_parsing() {
    let input = ApprovalPromptInput {
        turn_id: "t1".into(),
        request_id: "ap-1".into(),
        version: 2,
        tool: "run_command".into(),
        args_preview: "ls".into(),
        reason: "check".into(),
        expires_in_ms: 120_000,
    };
    let btns = approval_prompt(&input, true);
    assert_eq!(btns.kind, ApprovalPromptKind::Buttons);
    let reply = approval_prompt(&input, false);
    assert_eq!(reply.kind, ApprovalPromptKind::Reply);
    assert!(reply.text.contains("1 ap-1 v2"));

    assert_eq!(
        parse_approval_reply("  1  ap-1  v2 "),
        Some(ApprovalReply {
            request_id: "ap-1".into(),
            version: 2,
            approved: true,
        })
    );
    assert_eq!(
        parse_approval_reply("2 ap-1 v3"),
        Some(ApprovalReply {
            request_id: "ap-1".into(),
            version: 3,
            approved: false,
        })
    );
    assert!(parse_approval_reply("yes ap-1 v2").is_none());
    assert_eq!(pairing_code(6).len(), 6);
}

#[test]
fn split_message_prefers_halfway_newlines() {
    let parts = split_message("alpha\nbeta\ngamma", 11);
    assert_eq!(parts, vec!["alpha\nbeta", "gamma"]);
}

#[test]
fn approval_card_and_action_round_trip() {
    let req = ApprovalRequestedNotification {
        turn_id: "t1".into(),
        request_id: "ap-9".into(),
        tool: "run_command".into(),
        args_preview: "echo hi".into(),
        reason: "why".into(),
        expires_in_ms: 60_000,
        version: 1,
    };
    let card = approval_card(&req, None, false);
    let val = &card["elements"][1]["actions"][0]["value"];
    let parsed = approval_action_of(val).expect("valid approval action");
    assert_eq!(
        parsed,
        ApprovalAction {
            jeeves: "approval".into(),
            turn_id: "t1".into(),
            request_id: "ap-9".into(),
            approved: true,
            version: Some(1),
            bind_to_sender: None,
        }
    );
    assert_eq!(
        answer_line(
            &parsed,
            &ApprovalAnswer {
                accepted: false,
                answered_by: Some("telegram:7".into()),
            },
            "lark:ou_1"
        ),
        "Already answered by telegram:7; nothing changed."
    );
}

#[test]
fn lark_proto_preserves_64bit_ids_and_ack_echoes_headers() {
    let original = LarkFrame {
        seq_id: 42,
        log_id: 9_007_199_254_740_993,
        service: 12345,
        method: METHOD_DATA,
        headers: vec![
            LarkFrameHeader {
                key: "type".into(),
                value: "event".into(),
            },
            LarkFrameHeader {
                key: "message_id".into(),
                value: "om_1".into(),
            },
        ],
        payload_encoding: "utf8".into(),
        payload_type: "json".into(),
        payload: Some(br#"{"hello":"world"}"#.to_vec()),
        log_id_new: "9007199254740993".into(),
    };
    let encoded = encode_frame(&original);
    let decoded = decode_frame(&encoded).unwrap();
    assert_eq!(decoded, original);
    assert_eq!(header_value(&decoded, "type"), "event");

    let ack = build_ack(&decoded);
    assert_eq!(ack.seq_id, original.seq_id);
    assert_eq!(ack.log_id, original.log_id);
    assert_eq!(header_value(&ack, "biz_rt"), "0");

    let ping = build_ping(99, 7);
    assert_eq!(ping.method, METHOD_CONTROL);
    assert_eq!(header_value(&ping, "type"), "ping");
    assert_eq!(
        ping_interval_of(&LarkFrame {
            payload: Some(br#"{"PingInterval":15}"#.to_vec()),
            ..LarkFrame::default()
        }),
        Some(15_000)
    );
    assert_eq!(
        ping_interval_of(&LarkFrame {
            payload: Some(br#"{"PingInterval":5}"#.to_vec()),
            ..LarkFrame::default()
        }),
        None
    );
    assert_eq!(service_id_of("wss://x.example/ws?service_id=456"), 456);
    assert_eq!(strip_mention_keys("@_user_1 hello   world"), "hello world");
}

#[tokio::test]
async fn lark_inbox_reassembles_out_of_order_fragments() {
    let home = tempfile::tempdir().unwrap();
    let db = jeeves_state::open(&home.path().join("state.db"))
        .await
        .unwrap();
    let inbox = ChannelInbox::new(db.clone(), "one");
    let other = ChannelInbox::new(db, "two");
    other.admit("m1", 1, 0, b"other account").await.unwrap();
    inbox.admit("m1", 2, 1, b"world").await.unwrap();
    assert!(inbox.ready(None).await.unwrap().is_empty());
    inbox.admit("m1", 2, 0, b"hello ").await.unwrap();
    assert_eq!(inbox.ready(None).await.unwrap(), vec!["m1"]);
    assert_eq!(inbox.body("m1").await.unwrap(), b"hello world");
    assert!(inbox.admit("m1", 3, 0, b"x").await.is_err());
    inbox.finish("m1").await.unwrap();
    assert_eq!(other.body("m1").await.unwrap(), b"other account");
    assert_eq!(other.ready(None).await.unwrap(), vec!["m1"]);
    assert!(inbox.ready(None).await.unwrap().is_empty());
}

struct FakeReporter {
    notices: Mutex<VecDeque<ChannelNotice>>,
    fail_first: Mutex<bool>,
    acked: Mutex<Vec<String>>,
}

impl ReportDeps for FakeReporter {
    fn claim(&self) -> BoxFuture<'_, Result<Option<ChannelNotice>>> {
        Box::pin(async { Ok(self.notices.lock().unwrap().pop_front()) })
    }

    fn send<'a>(&'a self, _notice: &'a ChannelNotice) -> BoxFuture<'a, Result<String>> {
        Box::pin(async {
            let mut fail = self.fail_first.lock().unwrap();
            if *fail {
                *fail = false;
                bail!("network blip");
            }
            Ok("om_sent".into())
        })
    }

    fn ack<'a>(&'a self, id: &'a str, _remote_id: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.acked.lock().unwrap().push(id.to_string());
            Ok(())
        })
    }

    fn on_log(&self, _text: &str) {}
}

#[tokio::test]
async fn task_reporter_acks_only_after_successful_send() {
    let deps = Arc::new(FakeReporter {
        notices: Mutex::new(VecDeque::from([
            ChannelNotice {
                id: "n1".into(),
                chat_id: "oc_1".into(),
                message_id: "om_0".into(),
                text: "done".into(),
            },
            ChannelNotice {
                id: "n2".into(),
                chat_id: "oc_1".into(),
                message_id: "om_0".into(),
                text: "done 2".into(),
            },
        ])),
        fail_first: Mutex::new(true),
        acked: Mutex::new(Vec::new()),
    });
    let reporter = TaskReporter::new(deps.clone());
    reporter.drain().await;
    assert_eq!(*deps.acked.lock().unwrap(), vec!["n2"]);
}

struct MockRuntime {
    tx: broadcast::Sender<ServerNotification>,
    calls: Mutex<Vec<String>>,
}

impl RuntimeClient for MockRuntime {
    fn request<'a>(
        &'a self,
        method: &'a str,
        _params: Value,
    ) -> BoxFuture<'a, std::result::Result<Value, RpcCallError>> {
        Box::pin(async move {
            self.calls.lock().unwrap().push(method.to_string());
            if method == methods::SESSION_MAIN {
                return Ok(json!({ "sessionId": MAIN_SESSION }));
            }
            if method == methods::INTERACTION_START {
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(ServerNotification::TextDelta(TextDeltaNotification {
                        turn_id: "turn-1".into(),
                        delta: "hello".into(),
                    }));
                    let _ = tx.send(ServerNotification::TurnCompleted(Box::new(
                        TurnCompletedNotification {
                            turn_id: "turn-1".into(),
                            reply: "hello, world".into(),
                            iterations: 1,
                            meta: serde_json::from_value::<TurnMeta>(json!({
                                "iterations": 1,
                                "latencyMs": 1,
                                "tools": [],
                                "model": "mock-model",
                            }))
                            .unwrap(),
                            usage: None,
                        },
                    )));
                });
                return Ok(json!({ "turnId": "turn-1" }));
            }
            Ok(Value::Null)
        })
    }

    fn subscribe(&self) -> broadcast::Receiver<ServerNotification> {
        self.tx.subscribe()
    }
}

#[tokio::test]
async fn bridge_folds_notifications_into_turn_outcome() {
    let (tx, _) = broadcast::channel(16);
    let runtime = Arc::new(MockRuntime {
        tx,
        calls: Mutex::new(Vec::new()),
    });
    let bridge = JeevesBridge::new(runtime.clone());
    let outcome = bridge
        .ask("lark:oc_1", "hi", None, Some("lark:m1"), None, None)
        .await
        .unwrap();
    assert_eq!(outcome.session_id, MAIN_SESSION);
    assert_eq!(outcome.reply, "hello, world");
    assert_eq!(outcome.iterations, 1);
    assert_eq!(outcome.model.as_deref(), Some("mock-model"));
}
