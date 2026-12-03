use super::*;
use jeeves_provider::mock::Mock;
use std::{fs, path::Path};

pub(super) const INSTRUCTION: &str =
    "请给 lin@example.test 起草一封邮件，主题是会议，正文是「周一见。」";

fn configure_mail(home: &Path) {
    let email = json!({
        "username": "owner@example.test", "from": "owner@example.test",
        "oauth": {"provider": "google", "client_id": "fixture"},
        "imap":{"host":"localhost", "port":993, "security":"tls"},
        "smtp":{"host":"localhost", "port":465, "security":"tls"},
        "allow_recipients":["lin@example.test"], "live":false
    });
    fs::write(
        home.join("connectors.json"),
        json!({"email":email}).to_string(),
    )
    .unwrap();
}

#[tokio::test]
async fn main_mail_request_writes_one_local_draft_without_creating_a_task() {
    let (home, server, model) = setup_with_settings(jeeves_config::Settings {
        exec_enabled: true,
        ..Default::default()
    })
    .await;
    configure_mail(home.path());
    send(&server, INSTRUCTION, "draft", None).await.unwrap();
    {
        let received = model.calls.lock().unwrap();
        for tool in ["find_tools", "write_file"] {
            assert!(received[0].tools.iter().any(|t| t.name == tool));
        }
        assert!(
            received[0]
                .system_text()
                .unwrap()
                .contains("Deliver the requested result here")
        );
    }
    send(&server, INSTRUCTION, "draft", None).await.unwrap();
    assert!(server.engine.tasks.list(10).await.unwrap().is_empty());
    let drafts: Vec<_> = fs::read_dir(home.path().join("outbox"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("email-")
        })
        .collect();
    assert_eq!(drafts.len(), 1);
    let draft: serde_json::Value = serde_json::from_slice(&fs::read(&drafts[0]).unwrap()).unwrap();
    assert_eq!(draft["to"], json!(["lin@example.test"]));
    assert_eq!(draft["subject"], "会议");
    assert_eq!(draft["body"], "周一见。");
}

#[tokio::test]
async fn default_main_discovery_keeps_misses_hidden_and_opens_host_tools() {
    let (home, server, _) = setup().await;
    configure_mail(home.path());
    let model = Arc::new(Mock::with_outcomes(vec![
        Mock::context_overflow(),
        Ok(Mock::tool_use(
            "miss",
            "find_tools",
            json!({"query":"qzx_no_such_capability_x91"}),
        )),
        Ok(Mock::tool_use(
            "search",
            "find_tools",
            json!({"query":"email_send"}),
        )),
        Ok(Mock::tool_use(
            "task-search",
            "find_tools",
            json!({"query":"task"}),
        )),
        Ok(Mock::tool_use(
            "work-search",
            "find_tools",
            json!({"query":"recurring_work"}),
        )),
        Ok(Mock::text("工具已检查。")),
    ]));
    server.install_provider(Resolved {
        client: model.clone(),
        ..server.resolved().unwrap()
    });
    send(&server, "主聊天可以查到哪些邮件工具？", "discover", None)
        .await
        .unwrap();
    let received = model.received.lock().unwrap();
    assert_eq!(received.len(), 6);
    let names = |i: usize| {
        received[i]
            .tools
            .iter()
            .map(|tool| tool.name.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(1), names(2));
    for name in ["task", "recurring_work", "email_send"] {
        assert!(!names(0).contains(&name));
    }
    assert!(names(3).contains(&"email_send"));
    assert!(names(4).contains(&"task"));
    assert!(names(5).contains(&"recurring_work"));
}

#[tokio::test]
async fn eager_main_discovery_reports_that_the_tool_table_is_complete() {
    let (_home, server, _) = setup_with_settings(jeeves_config::Settings {
        tool_policy: "eager".into(),
        ..Default::default()
    })
    .await;
    let model = Arc::new(Mock::new(vec![
        Mock::tool_use("lookup", "find_tools", json!({"query":"task"})),
        Mock::text("工具已检查。"),
    ]));
    server.install_provider(Resolved {
        client: model.clone(),
        ..server.resolved().unwrap()
    });
    send(&server, "有哪些任务工具？", "discover", None)
        .await
        .unwrap();
    let received = model.received.lock().unwrap();
    let [first, next] = received.as_slice() else {
        panic!("expected one tool lookup and its result");
    };
    assert!(first.tools.iter().any(|tool| tool.name == "task"));
    let result = next
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .find_map(|block| match block {
            jeeves_provider::ContentBlock::ToolResult {
                tool_use_id,
                content,
            } if tool_use_id == "lookup" => Some(content),
            _ => None,
        })
        .expect("lookup result");
    assert!(
        result.contains("tool table is already complete"),
        "{result}"
    );
}
