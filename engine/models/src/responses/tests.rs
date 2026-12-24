use super::*;
use crate::Reasoning;
use jeeves_kernel::{Exchange, Reply};
use std::sync::{Arc, Mutex};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{WebSocketStream, accept_async};

type Peer = WebSocketStream<TcpStream>;
async fn put(peer: &mut Peer, e: Value) {
    peer.send(Message::Text(e.to_string().into()))
        .await
        .unwrap();
}
async fn get(peer: &mut Peer) -> Value {
    let data = peer.next().await.unwrap().unwrap();
    serde_json::from_str(data.to_text().unwrap()).unwrap()
}

fn message(text: &str, images: Value) -> Exchange<Value> {
    Exchange {
        reply: Reply {
            text: String::new(),
            calls: vec![],
            usage: Default::default(),
            state: json!({"role":"user","content":text,"images":images}),
        },
        observations: vec![],
    }
}

fn request(history: &[Exchange<Value>]) -> Request<'_, Value> {
    Request {
        prompt: "original",
        history,
        action: None,
        images: &[],
    }
}

fn opened(id: &str) -> Value {
    json!({"type":"response.created","response":{"id":id}})
}
fn done(id: &str, output: Value) -> Value {
    json!({"type":"response.completed","response":{"id":id,"status":"completed","output":[output],"usage":{"input_tokens":2,"output_tokens":1}}})
}

#[tokio::test]
async fn text_is_streamed_before_completion_but_tool_fragments_are_not() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut client = Client::anonymous(Provider::Gpt, "gpt-6.1-terra")
        .unwrap()
        .with_api_base(&format!("http://{}/v1", listener.local_addr().unwrap()))
        .unwrap()
        .with_delta_observer(move |delta| {
            if let crate::Delta::Text(part) = delta {
                tx.send(part).unwrap();
            }
        });
    let server = async {
        let mut peer = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        assert_eq!(get(&mut peer).await["model"], "gpt-6.1-terra");
        put(&mut peer, opened("live")).await;
        for (kind, delta) in [
            ("response.function_call_arguments.delta", "do not send"),
            ("response.output_text.delta", ""),
            ("response.output_text.delta", "first"),
            ("response.output_text.delta", " second"),
        ] {
            put(
                &mut peer,
                json!({"type":kind,"delta":delta,"response_id":"live"}),
            )
            .await;
        }
        assert_eq!(rx.recv().await.as_deref(), Some("first"));
        assert_eq!(rx.recv().await.as_deref(), Some(" second"));
        put(
            &mut peer,
            done(
                "live",
                json!({"type":"message","role":"assistant",
            "content":[{"type":"output_text","text":"first second"}]}),
            ),
        )
        .await;
    };
    let caller = async {
        let mut session = ResponsesSession::default();
        let result = session
            .complete_if(&mut client, request(&[]), &|_| true)
            .await
            .unwrap();
        assert!(session.first_delta().is_some());
        session.reset();
        assert!(session.first_delta().is_none());
        assert_eq!(result.text, "first second");
        assert!(result.calls.is_empty());
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(server, caller)
    })
    .await
    .unwrap();
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn a_late_delta_from_another_response_never_reaches_the_observer() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = local(&listener).with_delta_observer(|_| panic!("foreign delta"));
    let server = async {
        let mut peer = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        get(&mut peer).await;
        put(&mut peer, opened("active")).await;
        put(
            &mut peer,
            json!({"type":"response.output_text.delta",
            "response_id":"old","delta":"ignored"}),
        )
        .await;
    };
    let user = async {
        let mut session = ResponsesSession::default();
        let reply = session
            .complete_if(&mut client, request(&[]), &|_| true)
            .await;
        assert!(matches!(reply, Err(Error::InvalidResponse)));
        assert!(!session.connected());
    };
    timeout(Duration::from_secs(4), async { tokio::join!(user, server) })
        .await
        .unwrap();
}

async fn exercise(pending: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let reports = Arc::new(Mutex::new(Vec::new()));
    let events = reports.clone();
    let mut client = Client::anonymous(Provider::Gpt, "gpt-6.1-terra")
        .unwrap()
        .with_api_base(&format!("http://{}/v1", listener.local_addr().unwrap()))
        .unwrap()
        .with_request_observer(move |e| events.lock().unwrap().push(e))
        .with_reasoning(Reasoning::Low);
    let (ready, rx) = tokio::sync::oneshot::channel();
    let server = async {
        let mut peer = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        let first = get(&mut peer).await;
        assert_eq!(first["type"], "response.create");
        assert_eq!(first["reasoning"]["effort"], "low");
        assert_eq!(first["store"], false);
        assert!(first.get("stream").is_none());
        put(
            &mut peer,
            json!({"type":"codex.response.metadata","headers":{}}),
        )
        .await;
        put(&mut peer, json!({"type":"codex.rate_limits"})).await;
        put(&mut peer, opened("parent")).await;
        // Wait for proof the decoder consumed the created event, no timer races.
        peer.send(Message::Ping(Default::default())).await.unwrap();
        assert!(matches!(peer.next().await, Some(Ok(Message::Pong(_)))));
        ready.send(()).unwrap();
        let correction = get(&mut peer).await;
        assert_eq!(correction["type"], "response.steer");
        assert_eq!(correction.as_object().unwrap().len(), 3);
        assert_eq!(correction["previous_response_id"], "parent");
        assert_eq!(correction["input"][0]["content"], "Friday");
        assert!(correction.to_string().contains("NEW"));
        assert!(!correction.to_string().contains("original"));
        let s = json!({"id":"correction","previous_response_id":"parent"});
        put(
            &mut peer,
            json!({"type":"response.steer.accepted","steer":s}),
        )
        .await;
        if pending {
            let call =
                json!({"type":"function_call","name":"bash","arguments":"{}","call_id":"stale"});
            put(&mut peer, done("parent", call)).await;
            put(&mut peer,json!({"type":"response.steer.pending","steer":s,"required_input":[{"type":"function_call_output","call_id":"stale","name":"bash"}]})).await;
            let output = get(&mut peer).await;
            assert_eq!(output["previous_response_id"], "parent");
            assert_eq!(output["input"].as_array().unwrap().len(), 1);
            assert_eq!(output["input"][0]["call_id"], "stale");
            assert!(!output.to_string().contains("Friday"));
            assert!(output.to_string().contains("Not executed"));
        } else {
            put(&mut peer,json!({"type":"response.incomplete","response":{"id":"parent","incomplete_details":{"reason":"steered"},"usage":{"input_tokens":1,"output_tokens":0}}})).await;
        }
        let answer = json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":"corrected"}]});
        put(&mut peer, opened("new")).await;
        put(&mut peer, done("new", answer.clone())).await;
        put(&mut peer, json!({"type":"responsesapi.websocket_timing"})).await;
        let next = get(&mut peer).await;
        assert_eq!(next["type"], "response.create");
        assert!(next.get("previous_response_id").is_none());
        assert_eq!(next["reasoning"]["effort"], "medium");
        assert_eq!(next["model"], first["model"]);
        assert!(!next.to_string().contains("NEW"));
        put(&mut peer, opened("check")).await;
        put(&mut peer, done("check", answer)).await;
    };
    let user = async {
        let mut lane = ResponsesSession::default();
        if pending {
            lane.preconnect(&client).await.unwrap();
            lane.preconnect(&client).await.unwrap();
            assert!(lane.connected());
            assert!(reports.lock().unwrap().is_empty());
        }
        let count = std::sync::atomic::AtomicUsize::new(0);
        let allow = |_: usize| {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            true
        };
        tokio::select! {
            v=lane.complete_if(&mut client,request(&[]),&allow)=>panic!("old decision returned: {:?}",v.err()),
            r=rx=>r.unwrap(),
        }
        let update = [
            message("Friday", Value::Null),
            message("updated", json!(["data:image/png;base64,NEW"])),
        ];
        let reply = lane
            .complete_if(&mut client, request(&update), &allow)
            .await
            .unwrap();
        assert!(reply.calls.is_empty());
        assert_eq!(reply.text, "corrected");
        client = client.with_reasoning(Reasoning::Medium);
        lane.complete_if(&mut client, request(&[]), &allow)
            .await
            .unwrap();
        let events = reports.lock().unwrap();
        assert_eq!(count.into_inner(), if pending { 4 } else { 3 });
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, RequestEvent::Started { .. }))
                .count(),
            3
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, RequestEvent::Reported(_)))
                .count(),
            3
        );
    };
    timeout(Duration::from_secs(5), async { tokio::join!(server, user) })
        .await
        .unwrap();
}

#[tokio::test]
async fn steering_keeps_only_the_confirmed_successor() {
    exercise(false).await
}
#[tokio::test]
async fn superseded_calls_receive_one_truthful_skipped_receipt() {
    exercise(true).await
}

#[tokio::test]
async fn cold_idle_sockets_refresh_but_active_steering_keeps_its_lane() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = local(&listener);
    let user = async {
        let mut session = ResponsesSession::default();
        session.start_preconnect(&client).unwrap();
        session.start_preconnect(&client).unwrap();
        assert_eq!(session.opening.len(), 1);
        session.preconnect(&client).await.unwrap();
        let lane = session.lane.as_mut().unwrap();
        lane.idle_since = Instant::now() - Duration::from_secs(61);
        lane.active = Some("ongoing".into());
        session.start_preconnect(&client).unwrap();
        assert_eq!(session.opening.len(), 0);
        session.lane.as_mut().unwrap().active = None;
        session.preconnect(&client).await.unwrap();
        assert!(session.connected());
        session.reset();
        assert!(!session.connected());
    };
    let server = async {
        for _ in 0..2 {
            let mut peer = accept_async(listener.accept().await.unwrap().0)
                .await
                .unwrap();
            assert!(!matches!(peer.next().await, Some(Ok(Message::Text(_)))));
        }
    };
    timeout(Duration::from_secs(3), async { tokio::join!(user, server) })
        .await
        .unwrap();
}

#[tokio::test]
async fn preparation_does_not_generate_or_cross_a_rotated_credential() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = local(&listener);
    let service = async {
        let mut first = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        assert!(!matches!(first.next().await, Some(Ok(Message::Text(_)))));
        let mut second = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        assert_eq!(get(&mut second).await["type"], "response.create");
        put(&mut second, opened("only")).await;
        let answer = json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]});
        put(&mut second, done("only", answer)).await;
    };
    let user = async {
        let mut session = ResponsesSession::default();
        session.preconnect(&client).await.unwrap();
        client.set_token("rotated-test-token").unwrap();
        let reply = session
            .complete_if(&mut client, request(&[]), &|_| true)
            .await
            .unwrap();
        assert_eq!(reply.text, "ok");
    };
    timeout(Duration::from_secs(4), async {
        tokio::join!(service, user)
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn incomplete_wrong_parent_or_truncated_output_never_dispatches_or_retries() {
    let tool = json!({"type":"function_call","name":"bash","arguments":"{}","call_id":"old"});
    let mut incomplete = done("mine", tool.clone());
    incomplete["type"] = "response.incomplete".into();
    for terminal in [incomplete, done("not-mine", tool.clone()), Value::Null] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = local(&listener);
        let server = async {
            let mut peer = accept_async(listener.accept().await.unwrap().0)
                .await
                .unwrap();
            get(&mut peer).await;
            put(&mut peer, opened("mine")).await;
            put(
                &mut peer,
                json!({"type":"response.output_item.done","item":tool}),
            )
            .await;
            if !terminal.is_null() {
                put(&mut peer, terminal).await;
            }
        };
        let user = async {
            let mut session = ResponsesSession::default();
            let calls = std::sync::atomic::AtomicUsize::new(0);
            let v = session
                .complete_if(&mut client, request(&[]), &|_| {
                    calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0
                })
                .await;
            assert!(v.is_err());
            assert_eq!(calls.into_inner(), 1);
            assert!(!session.connected());
        };
        timeout(Duration::from_secs(3), async { tokio::join!(user, server) })
            .await
            .unwrap();
    }
}

#[derive(Clone, Copy)]
enum Interruption {
    Rejected,
    Lost,
    WrongId,
    Reset,
    BeforeCreated,
    WrongSuccessor,
    MissingTool,
}

fn local(listener: &TcpListener) -> Client {
    Client::anonymous(Provider::Gpt, "gpt-6.1-terra")
        .unwrap()
        .with_api_base(&format!("http://{}/v1", listener.local_addr().unwrap()))
        .unwrap()
}

async fn interrupt(mode: Interruption) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = local(&listener);
    let (ready, rx) = tokio::sync::oneshot::channel();
    let server = async {
        let mut peer = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        get(&mut peer).await;
        if !matches!(mode, Interruption::BeforeCreated) {
            put(&mut peer, opened("first")).await;
            peer.send(Message::Ping(Default::default())).await.unwrap();
            assert!(matches!(peer.next().await, Some(Ok(Message::Pong(_)))));
        }
        ready.send(()).unwrap();
        if matches!(mode, Interruption::Reset | Interruption::BeforeCreated) {
            assert!(!matches!(peer.next().await, Some(Ok(Message::Text(_)))));
            return;
        }
        let sent = get(&mut peer).await;
        assert_eq!(sent["type"], "response.steer");
        let steer = json!({"id":"s1","previous_response_id":"first"});
        put(
            &mut peer,
            json!({"type":"response.steer.accepted","steer":steer}),
        )
        .await;
        match mode {
            Interruption::Lost => (),
            Interruption::Rejected | Interruption::WrongId => {
                let id = if matches!(mode, Interruption::Rejected) {
                    "s1"
                } else {
                    "bad"
                };
                put(
                    &mut peer,
                    json!({"type":"response.steer.failed","steer":{
                    "id":id,"previous_response_id":"first","input":sent["input"]},
                    "error":{"code":"steering_not_supported"}}),
                )
                .await;
            }
            Interruption::WrongSuccessor => {
                put(&mut peer,json!({"type":"response.incomplete","response":{"id":"first","incomplete_details":{"reason":"steered"}}})).await;
                put(&mut peer,json!({"type":"response.created","response":{"id":"successor","previous_response_id":"wrong"}})).await;
            }
            Interruption::MissingTool => {
                let call =
                    json!({"type":"function_call","name":"bash","arguments":"{}","call_id":"old"});
                put(&mut peer, done("first", call)).await;
                put(
                    &mut peer,
                    json!({"type":"response.steer.pending","steer":steer,"required_input":[]}),
                )
                .await;
                assert!(!matches!(peer.next().await, Some(Ok(Message::Text(_)))));
            }
            _ => unreachable!(),
        }
    };
    let user = async {
        let mut session = ResponsesSession::default();
        let admissions = std::sync::atomic::AtomicUsize::new(0);
        // Reject a third attempt at admission, before sending any HTTP body.
        let allow = |_: usize| admissions.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 2;
        tokio::select! {
            _=session.complete_if(&mut client,request(&[]),&allow)=>panic!("stale reply"),
            r=rx=>r.unwrap()
        };
        if matches!(mode, Interruption::Reset) {
            session.reset();
        }
        if matches!(mode, Interruption::Reset | Interruption::BeforeCreated) {
            assert!(!session.connected());
            return;
        }
        let update = [
            message("Correction", Value::Null),
            message("current view", json!(["data:image/png;base64,NEW"])),
        ];
        let result = session
            .complete_if(&mut client, request(&update), &allow)
            .await;
        assert!(result.is_err() && !session.connected());
        let rejected = matches!(mode, Interruption::Rejected);
        assert_eq!(matches!(result, Err(Error::NotSent)), rejected);
        assert_eq!(admissions.into_inner(), if rejected { 3 } else { 2 });
    };
    timeout(Duration::from_secs(4), async { tokio::join!(server, user) })
        .await
        .unwrap();
}

#[tokio::test]
async fn only_explicit_matched_steer_failure_allows_a_new_decision() {
    for mode in [
        Interruption::Rejected,
        Interruption::WrongId,
        Interruption::Lost,
        Interruption::WrongSuccessor,
        Interruption::MissingTool,
    ] {
        interrupt(mode).await;
    }
}

#[tokio::test]
async fn takeover_or_cancellation_before_created_drops_the_socket() {
    interrupt(Interruption::Reset).await;
    interrupt(Interruption::BeforeCreated).await;
}
