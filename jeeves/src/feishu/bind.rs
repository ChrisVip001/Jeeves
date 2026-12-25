//! Link one Feishu account by sending the bot a one-time code.
use super::{Feishu, Link};
use crate::GeneralHost;
use crate::followups::minute;
use serde_json::{Value, json};
use std::time::Duration;

const USAGE: &str = "usage: jeeves feishu bind|unbind|status";
const WAIT: Duration = Duration::from_secs(600);

fn text(error: std::io::Error) -> String {
    error.to_string()
}

pub async fn command(host: &GeneralHost, args: &[String]) -> Result<i32, String> {
    let [action] = args else {
        return Err(USAGE.into());
    };
    match action.as_str() {
        "bind" => bind(host).await,
        "unbind" => {
            host.save_feishu(None).map_err(text)?;
            println!("Feishu is unlinked.");
            Ok(0)
        }
        "status" => {
            let linked = host.feishu_link().is_some();
            println!("Linked: {}", if linked { "yes" } else { "no" });
            if linked {
                let owner = host.owner_account().map_err(text)?;
                let (waiting, error) = owner.deliveries().delivery_status().map_err(text)?;
                println!("Waiting to send: {waiting}");
                if let Some(error) = error {
                    println!("Last failure: {error}");
                }
            }
            Ok(0)
        }
        _ => Err(USAGE.into()),
    }
}

async fn bind(host: &GeneralHost) -> Result<i32, String> {
    if host.feishu_link().is_some() {
        return Err("Feishu is already linked. Run jeeves feishu unbind first.".into());
    }
    let owner = host.owner_account().map_err(text)?;
    // Feishu gives each event to one connection, so nothing else may listen.
    let fence = jeeves_runtime::storage::fence(&host.home().join("personal/feishu"));
    let _fence = fence.map_err(|error| match error.kind() {
        std::io::ErrorKind::WouldBlock => {
            "Another Feishu connection is still open. Try again shortly.".to_owned()
        }
        _ => text(error),
    })?;
    let mut app_id = String::new();
    eprint!("App ID: ");
    std::io::stdin().read_line(&mut app_id).map_err(text)?;
    let app_secret = read_secret_line("App Secret (input hidden): ")?;
    let mut link = Link {
        app_id: app_id.trim().to_owned(),
        app_secret: app_secret.trim().to_owned(),
        open_id: String::new(),
    };
    if link.app_id.is_empty() || link.app_secret.is_empty() {
        return Err("App ID and App Secret are required.".into());
    }
    let feishu = Feishu::new(link.clone())?;
    // Reports a wrong ID or secret before asking for anything else.
    feishu.token().await?;
    let code = crate::identity::random_token().map_err(text)?[..8].to_uppercase();
    println!("Send this code to the bot in a private Feishu chat within 10 minutes: {code}");
    let listen = async {
        loop {
            match feishu.listen(|event| (None, sender(event, &code))).await {
                Ok(open_id) => return open_id,
                Err(error) => eprintln!("Feishu reconnecting: {error}"),
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    };
    link.open_id = tokio::time::timeout(WAIT, listen)
        .await
        .map_err(|_| "No code arrived. Nothing was linked.")?;
    let now = minute();
    owner.deliveries().drop_deliveries(now).map_err(text)?;
    host.save_feishu(Some(&link)).map_err(text)?;
    let body = json!({"kind":"notice", "text":"已绑定。提醒和审批会发到这里。"});
    owner
        .deliveries()
        .deliver(&format!("linked:{code}"), &body, now, now)
        .map_err(text)?;
    println!("Linked. The running Jeeves service sends a confirmation message.");
    Ok(0)
}

/// Who sent exactly `code` in a private chat.
fn sender(event: &Value, code: &str) -> Option<String> {
    let message = &event["event"]["message"];
    if event["header"]["event_type"] != "im.message.receive_v1" || message["chat_type"] != "p2p" {
        return None;
    }
    let content: Value = serde_json::from_str(message["content"].as_str()?).ok()?;
    let typed = content["text"].as_str()?.trim();
    let open_id = event["event"]["sender"]["sender_id"]["open_id"].as_str()?;
    (typed.eq_ignore_ascii_case(code) && !open_id.is_empty()).then(|| open_id.to_owned())
}

/// Read one line without echoing it.
pub fn read_secret_line(prompt: &str) -> Result<String, String> {
    use nix::sys::termios::{LocalFlags, SetArg, tcgetattr, tcsetattr};
    use std::io::{self, BufRead, Write};
    let stdin = io::stdin();
    eprint!("{prompt}");
    let _ = io::stderr().flush();
    let original = match tcgetattr(&stdin) {
        Ok(original) => {
            let mut hidden = original.clone();
            hidden.local_flags.remove(LocalFlags::ECHO);
            tcsetattr(&stdin, SetArg::TCSANOW, &hidden)
                .ok()
                .map(|()| original)
        }
        Err(_) => None,
    };
    let mut line = String::new();
    let result = stdin.lock().read_line(&mut line);
    if let Some(original) = original {
        let _ = tcsetattr(&stdin, SetArg::TCSANOW, &original);
        eprintln!();
    }
    result.map_err(|error| error.to_string())?;
    Ok(line)
}
