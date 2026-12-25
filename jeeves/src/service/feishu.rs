//! Deliver messages to the linked phone and turn its replies into events. A
//! resumed turn runs on its own task, so it never delays reminders.
use super::turns::{Submission, spawn_ui_turn};
use super::*;
use crate::commitments::{Account, Event, Kind};
use crate::feishu::{Ack, Feishu, decision_card};
use crate::followups::minute;
use crate::workbench::DecisionReply;

const PASS: Duration = Duration::from_secs(5);
/// Someone at the computer usually answers within this many minutes.
const GRACE: i64 = 1;

pub(super) async fn run(host: GeneralHost, info: Arc<ServerInfo>) {
    let mut last_error = None;
    loop {
        let error = session(&host, &info).await.err();
        if error != last_error
            && let Some(message) = &error
        {
            eprintln!("Feishu paused: {message}");
        }
        last_error = error;
        tokio::time::sleep(PASS).await;
    }
}

/// Runs until the link changes or the connection drops. Feishu gives each
/// event to one connection, so only one service may hold the fence.
async fn session(host: &GeneralHost, info: &Arc<ServerInfo>) -> Result<(), String> {
    let Some(link) = host.feishu_link() else {
        return Ok(());
    };
    let text = |error: std::io::Error| error.to_string();
    let fence = jeeves_runtime::storage::fence(&host.home().join("personal/feishu"));
    let _fence = match fence {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
        fence => fence.map_err(text)?,
    };
    let owner = host.owner_account().map_err(text)?;
    let feishu = Feishu::new(link.clone())?;
    let listen = async {
        loop {
            let result = feishu
                .listen(|event| (receive(&owner, &feishu, event), None::<()>))
                .await;
            if let Err(error) = result {
                eprintln!("Feishu reconnecting: {error}");
            }
            tokio::time::sleep(PASS * 2).await;
        }
    };
    let send = async {
        loop {
            if host.feishu_link().as_ref() != Some(&link) {
                return Ok(());
            }
            pass(host, info, &owner, &feishu).await?;
            tokio::time::sleep(PASS).await;
        }
    };
    tokio::select! {
        () = listen => Ok(()),
        result = send => result,
    }
}

fn receive(owner: &Account, feishu: &Feishu, event: &Value) -> Option<Ack> {
    if event["header"]["event_type"] != "card.action.trigger" {
        return None;
    }
    let ack = |ok, text: &str| {
        Some(Ack {
            ok,
            text: text.into(),
        })
    };
    let Some(answer) = feishu.answer(event) else {
        return ack(false, "无法处理这个操作。");
    };
    let saved = serde_json::to_string(&answer.reply)
        .map_err(std::io::Error::other)
        .and_then(|reply| {
            owner
                .deliveries()
                .push_reply(&answer.session, &reply, minute())
        });
    match saved {
        Ok(true) => ack(true, "已收到，正在处理。"),
        Ok(false) => ack(false, "已有一个答复在处理中。"),
        Err(_) => ack(false, "没有保存成功，请重试。"),
    }
}

async fn pass(
    host: &GeneralHost,
    info: &Arc<ServerInfo>,
    owner: &Account,
    feishu: &Feishu,
) -> Result<(), String> {
    let text = |error: std::io::Error| error.to_string();
    let now = minute();
    while let Some(event) = owner.claim_event(Kind::Decide, now).map_err(text)? {
        let result = decide(host, info, event.clone()).await;
        let error = result.err().map(std::io::Error::other);
        owner
            .settle_event(&event, now, error.as_ref())
            .map_err(text)?;
    }
    for item in host.pending_decisions().await? {
        let id = item["decision"]["id"].as_str().unwrap_or_default();
        let key = format!("decision:{id}");
        if owner.deliveries().has_delivery(&key).map_err(text)? {
            continue;
        }
        let field = |name: &str| item[name].as_str().unwrap_or_default();
        let body = decision_card(
            field("session"),
            field("title"),
            field("cwd"),
            &item["decision"],
        );
        let grace = if item["unattended"] == true { 0 } else { GRACE };
        owner
            .deliveries()
            .deliver(&key, &body, now, now + grace)
            .map_err(text)?;
    }
    // Quiet hours and vacation hold everything, including approvals.
    if owner
        .view()
        .and_then(|state| state.policy.next_wake(now, now))
        .map_err(text)?
        > now
    {
        return Ok(());
    }
    let wanted = |body: Value| async move {
        body["kind"] != "decision"
            || host
                .session_meta(body["session"].as_str().unwrap_or_default())
                .is_ok_and(|meta| {
                    meta.is_some_and(|m| {
                        m.decision_id.as_deref() == body["decision"]["id"].as_str()
                    })
                })
    };
    // A failed message has its own retry time and must not drop the connection.
    if let Some(error) = feishu
        .dispatch(owner.deliveries(), now, wanted)
        .await
        .map_err(text)?
    {
        eprintln!("Feishu message not sent: {error}");
    }
    Ok(())
}

/// Ok closes the event. An error retries it, which is safe because the session
/// consumes a decision before running anything it approved.
async fn decide(host: &GeneralHost, info: &Arc<ServerInfo>, event: Event) -> Result<(), String> {
    let id = event.trigger.subject.clone();
    let payload = event.payload.as_deref().unwrap_or_default();
    let reply: DecisionReply = serde_json::from_str(payload).map_err(|e| e.to_string())?;
    let held = host
        .session_meta(&id)
        .map_err(|e| e.to_string())?
        .and_then(|meta| meta.decision_id);
    if held.as_ref() != Some(&reply.id) {
        return Ok(());
    }
    if reply.declined() {
        host.decline_decision(&id, &reply).await?;
        publish_event(info, &id, json!({"type":"decision_closed","id":reply.id}));
        if let Ok(state) = ui_state(host, &id).await {
            publish_event(info, &id, json!({"type":"idle","state":state}));
        }
        return Ok(());
    }
    let claim = host.claim_turn(&id)?;
    let next = match host.check_decision_reply(&id, &reply).await {
        Ok(next) => next,
        Err(error) => return report(host, &event, &format!("答复没有生效：{error}")),
    };
    let submission = Submission::Decision(reply);
    let turn = spawn_ui_turn(
        host.clone(),
        info.clone(),
        id.clone(),
        submission,
        next,
        claim,
    );
    let host = host.clone();
    tokio::spawn(async move {
        let message = match turn.await {
            // A further request arrives as its own card.
            Ok(Ok(turn)) if turn.status == "waiting_for_user" => String::new(),
            Ok(Ok(turn)) => turn.answer.unwrap_or_else(|| "任务已结束。".into()),
            Ok(Err(error)) => format!("任务没有完成：{error}"),
            Err(error) => format!("任务中断：{error}"),
        };
        // One reply gets one attempt, even if the workspace later matches again.
        let settled = host
            .owner_account()
            .and_then(|owner| owner.settle_event(&event, minute(), None))
            .map_err(|e| e.to_string());
        if let Err(error) = settled.and_then(|()| report(&host, &event, &message)) {
            eprintln!("Feishu result not queued: {error}");
        }
    });
    // The turn closes the event. Until then a crash leaves it for another try.
    Err("Waiting for the session to take the reply.".into())
}

fn report(host: &GeneralHost, event: &Event, message: &str) -> Result<(), String> {
    if message.is_empty() {
        return Ok(());
    }
    let now = minute();
    host.owner_account()
        .and_then(|owner| {
            let body = json!({"kind":"notice", "text":message});
            owner
                .deliveries()
                .deliver(&format!("result:{}", event.id), &body, now, now)
        })
        .map_err(|e| e.to_string())
}
