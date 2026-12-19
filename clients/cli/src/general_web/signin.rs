//! A single short-lived, cancellable authorization per provider. Never publish
//! authorization URLs or user codes through shared settings, events or logs.
use super::*;

pub(super) struct Attempt {
    service: String,
    state: tokio::sync::watch::Receiver<Value>,
    task: tokio::task::AbortHandle,
}

impl Drop for Attempt {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) fn start(host: GeneralHost, info: &ServerInfo, service: &str, body: &Value) -> Vec<u8> {
    let mut attempts = info.signins.lock().unwrap();
    attempts.retain(|_, value| value.service != service);
    let id = random_token();
    let initial =
        json!({"id":id, "service":service, "url":null, "code":null, "done":false, "error":null});
    let (updates, state) = tokio::sync::watch::channel(initial.clone());
    let project = body["project"].as_str().map(str::to_owned);
    let new_account = body["new_account"].as_bool() == Some(true);
    let name = service.to_owned();
    let task = tokio::spawn(async move {
        let prompt = |url: &str, code: Option<&str>| {
            updates.send_modify(|state| {
                state["url"] = json!(url);
                state["code"] = json!(code);
            });
        };
        let login = host.authorize_connection(&name, project.as_deref(), new_account, &prompt);
        let result = tokio::time::timeout(Duration::from_secs(900), login)
            .await
            .unwrap_or_else(|_| Err("Sign-in timed out. Please retry.".to_owned()));
        updates.send_modify(|state| {
            state["url"] = Value::Null;
            state["code"] = Value::Null;
            state["done"] = json!(true);
            state["error"] = json!(result.err());
        });
    });
    attempts.insert(
        id,
        Attempt {
            service: service.to_owned(),
            state,
            task: task.abort_handle(),
        },
    );
    ok(json!({"signin":initial}))
}

pub(super) fn status(info: &ServerInfo, id: &str) -> Vec<u8> {
    let attempts = info.signins.lock().unwrap();
    match attempts.get(id) {
        Some(attempt) => ok(json!({"signin": *attempt.state.borrow()})),
        None => not_found("Sign-in expired or was cancelled. Please retry."),
    }
}

pub(super) fn cancel(info: &ServerInfo, id: &str) -> Vec<u8> {
    ok(json!({"ok": info.signins.lock().unwrap().remove(id).is_some()}))
}

pub(super) fn stop_service(info: &ServerInfo, service: &str) {
    info.signins
        .lock()
        .unwrap()
        .retain(|_, attempt| attempt.service != service);
}
