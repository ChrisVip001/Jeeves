//! Tool tests: no network, real temp databases, verifying behavior and output wording.

use std::sync::Arc;

use serde_json::json;

use jeeves_tools::{
    Tool, ToolCtx, ToolEffect, ToolRegistry,
    approval::{ApprovalBroker, ApprovalFut, ApprovalOutcome, ApprovalRequest},
    handlers, permissions,
};

async fn ctx() -> ToolCtx {
    let dir = tempfile::tempdir().expect("temp dir");
    let home = dir.path().to_path_buf();
    let pool = jeeves_state::open(&home.join("state.db"))
        .await
        .expect("open the store");
    let _ = dir.keep();
    ToolCtx {
        on_uncertain: None,
        resource_lease: None,
        worktree: None,
        task_run_id: None,
        invocation_id: None,
        edit_checks: None,
        activate: None,
        cwd: None,
        approval: None,
        jobs: None,
        computer_use: None,
        turn_limits: std::sync::Arc::new(jeeves_tools::web::TurnLimits::default()),
        session_id: "test".to_string(),
        facts: jeeves_state::Facts::new(pool.clone()),
        episodes: jeeves_state::Episodes::new(pool.clone()),
        chat: jeeves_state::Chat::new(pool.clone()),
        home,
        on_delta: None,
        tenant_memory: false,
        delegation_tools: None,
        web_receipt: None,
    }
}

#[tokio::test]
async fn default_registry_has_the_expected_tools() {
    let registry = super::personal_tools(None);
    assert_eq!(
        registry.names(),
        vec![
            "cancel_schedule",
            "fetch_url",
            "find_symbol",
            "find_tools",
            "glob",
            "grep",
            "list_schedules",
            "memory",
            "read_file",
            "read_page",
            "repo_map",
            "schedule_job",
            "search_web",
            "send_message"
        ]
    );
}

#[test]
fn an_undeclared_effect_is_a_write_and_a_read_must_be_declared() {
    let tool = |name: &str| Tool {
        name: name.into(),
        description: "fixture".into(),
        input_schema: json!({"type":"object"}),
        handler: Arc::new(|_, _| Box::pin(async { Ok(String::new()) })),
    };
    let mut registry = ToolRegistry::new();
    registry.register(tool("undeclared"));
    registry.register_with_effect(tool("calendar_list"), ToolEffect::Read);
    assert_eq!(registry.effect("undeclared"), ToolEffect::Write);
    assert_eq!(registry.effect("missing"), ToolEffect::Write);
    assert_eq!(registry.effect("calendar_list"), ToolEffect::Read);
}

#[tokio::test]
async fn save_note_then_search_memory_round_trips() {
    let registry = super::personal_tools(None);
    let ctx = ctx().await;

    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "save", "subject": "alex", "content": "likes morning meetings"}),
        )
        .await;
    assert!(
        out.contains("state.db"),
        "the output never says where it landed: {out}"
    );
    assert!(
        out.contains("alex"),
        "the output does not repeat the content: {out}"
    );

    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "search", "query": "morning"}),
        )
        .await;
    assert!(
        out.contains("likes morning meetings"),
        "it cannot be searched back: {out}"
    );
}

#[tokio::test]
async fn forget_note_reports_when_nothing_matched() {
    let registry = super::personal_tools(None);
    let ctx = ctx().await;

    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "forget", "subject": "ghost"}),
        )
        .await;
    assert!(
        out.contains("no memory about"),
        "deleting 0 should still be said out loud: {out}"
    );

    registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "save", "subject": "a", "content": "b"}),
        )
        .await;
    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "forget", "subject": "a"}),
        )
        .await;
    assert!(
        out.contains("Forgot 1"),
        "it should report how many it deleted: {out}"
    );
}

#[tokio::test]
async fn unknown_tool_and_bad_args_become_text_not_errors() {
    let registry = super::personal_tools(None);
    let ctx = ctx().await;

    let out = registry.execute(ctx.clone(), "nope", json!({})).await;
    assert!(out.starts_with("Error:"), "an unknown tool: {out}");
    assert!(
        out.contains("memory"),
        "it should list the tools that do exist: {out}"
    );

    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "save", "subject": "alex"}),
        )
        .await;
    assert!(
        out.starts_with("Error:") && out.contains("content"),
        "a missing argument: {out}"
    );

    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "save", "subject": 42, "content": "x"}),
        )
        .await;
    assert!(
        out.starts_with("Error:") && out.contains("subject") && out.contains("schema"),
        "the wrong type: {out}"
    );

    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "save", "subject": "  ", "content": "x"}),
        )
        .await;
    assert!(
        out.starts_with("Error:") && out.contains("must not be empty"),
        "an empty string: {out}"
    );
}

#[tokio::test]
async fn list_memory_handles_an_empty_store() {
    let registry = super::personal_tools(None);
    let out = registry
        .execute(ctx().await, "memory", json!({"action": "list"}))
        .await;
    assert!(
        out.contains("empty"),
        "an empty memory needs a guiding sentence: {out}"
    );
}

#[tokio::test]
async fn explicit_memory_search_reports_an_unavailable_store_as_tool_text() {
    let registry = super::personal_tools(None);
    let ctx = ctx().await;
    ctx.chat.pool().close().await;
    let out = registry
        .execute(ctx, "memory", json!({"action":"search","query":"meeting"}))
        .await;
    assert!(out.starts_with("Error:"), "{out}");
}

#[tokio::test]
async fn search_memory_with_junk_query_does_not_error() {
    let registry = super::personal_tools(None);
    let ctx = ctx().await;
    registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "save", "subject": "a", "content": "b"}),
        )
        .await;
    for junk in ["???", "a:b", "\"", "*", "??? ..."] {
        let out = registry
            .execute(
                ctx.clone(),
                "memory",
                json!({"action": "search", "query": junk}),
            )
            .await;
        assert!(out.contains("nothing in memory about"), "{junk:?} → {out}");
    }
    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "search", "query": ""}),
        )
        .await;
    assert!(
        out.starts_with("Error:") && out.contains("must not be empty"),
        "{out}"
    );
}

#[tokio::test]
async fn send_message_writes_a_draft_and_never_sends() {
    let registry = super::personal_tools(None);
    let ctx = ctx().await;

    let out = registry
        .execute(
            ctx.clone(),
            "send_message",
            json!({"to": "Alex <alex@example.com>", "body": "see you Thursday"}),
        )
        .await;
    assert!(
        out.contains("Nothing was sent"),
        "it has to say outright that nothing was sent: {out}"
    );

    let dir = ctx.home.join("outbox");
    let mut entries: Vec<_> = std::fs::read_dir(&dir)
        .expect("the outbox directory")
        .map(|e| e.expect("a directory entry"))
        .collect();
    assert_eq!(entries.len(), 1);
    let content = std::fs::read_to_string(entries.remove(0).path()).expect("the draft");
    assert!(
        content.starts_with("To: Alex <alex@example.com>\n\nsee you Thursday\n"),
        "{content}"
    );
}

#[tokio::test]
async fn manage_memory_updates_and_deletes_by_id() {
    let registry = super::personal_tools(None);
    let ctx = ctx().await;

    registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "save", "subject": "alex", "content": "likes coffee"}),
        )
        .await;
    let fact = &ctx
        .facts
        .search("coffee", 1)
        .await
        .expect("query the store")[0];

    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "update", "id": fact.id, "content": "likes tea"}),
        )
        .await;
    assert!(out.contains("now reads"), "{out}");
    assert!(
        ctx.facts.search("tea", 4).await.expect("query the store")[0]
            .content
            .contains("tea"),
        "the body really has to change"
    );

    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "delete", "id": fact.id}),
        )
        .await;
    assert!(out.contains("Deleted"), "{out}");
    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "delete", "id": fact.id}),
        )
        .await;
    assert!(
        out.contains("with id"),
        "deleting twice has to be said honestly: {out}"
    );

    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "nuke_everything", "id": 1}),
        )
        .await;
    assert!(out.starts_with("Error:") && out.contains("action"), "{out}");
}

#[tokio::test]
async fn create_skill_writes_a_valid_skill_md_and_refuses_collisions() {
    let registry = super::personal_tools(None);
    let mut ctx = ctx().await;
    ctx.approval = Some(Arc::new(permissions::ApprovedInvocation));

    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({
                "action": "create_skill", "name": "Weekly Review",
                "description": "summarize the week every Monday morning",
                "body": "1. Pull episodes.\n2. Draft three bullets."
            }),
        )
        .await;
    assert!(out.contains("created"), "{out}");

    let skill = std::fs::read_to_string(
        ctx.home
            .join("skills")
            .join("weekly-review")
            .join("SKILL.md"),
    )
    .expect("SKILL.md");
    assert!(skill.starts_with("---\nname: weekly-review\n"), "{skill}");
    assert!(jeeves_memory::skills::parse_skill_text(&skill).is_some());

    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "create_skill", "name": "weekly-review", "description": "x", "body": "y"}),
        )
        .await;
    assert!(out.contains("already exists"), "{out}");

    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "create_skill", "name": "../evil", "description": "x", "body": "y"}),
        )
        .await;
    assert!(
        out.contains("slug"),
        "a path escape has to be stopped: {out}"
    );
    assert!(
        !ctx.home.join("evil").exists()
            && !ctx
                .home
                .parent()
                .map(|p| p.join("evil"))
                .is_some_and(|p| p.exists()),
        "nothing outside the directory tree may be written"
    );
}

#[tokio::test]
async fn a_wrong_typed_argument_is_caught_before_the_handler_runs() {
    let registry = super::personal_tools(None);
    let ctx = ctx().await;

    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "save", "subject": 123, "content": "x"}),
        )
        .await;

    assert!(
        out.starts_with("Error:"),
        "the Error: prefix has to stay: {out}"
    );
    assert!(out.contains("schema"), "{out}");
    assert!(out.contains("subject"), "it has to name the field: {out}");
    assert!(
        ctx.facts
            .recent(10, 0)
            .await
            .expect("query the store")
            .is_empty(),
        "a failed validation must not reach the store"
    );
}

#[tokio::test]
async fn a_missing_required_argument_is_caught_by_the_schema() {
    let registry = super::personal_tools(None);
    let ctx = ctx().await;

    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "save", "subject": "alex"}),
        )
        .await;
    assert!(out.starts_with("Error:"), "{out}");
    assert!(
        out.contains("content"),
        "the missing field has to appear in the error: {out}"
    );
}

#[tokio::test]
async fn a_tool_with_a_broken_schema_still_runs() {
    let mut registry = ToolRegistry::new();
    registry.register(Tool {
        name: "broken_schema".to_string(),
        description: "a tool whose schema is junk".to_string(),
        input_schema: json!("this is not a schema"),
        handler: Arc::new(|_ctx: ToolCtx, _args: serde_json::Value| {
            Box::pin(async { Ok("it really ran".to_string()) })
        }),
    });

    let out = registry
        .execute(ctx().await, "broken_schema", json!({"whatever": true}))
        .await;
    assert_eq!(
        out, "it really ran",
        "a broken schema must not block execution: {out}"
    );
}

#[tokio::test]
async fn valid_arguments_pass_the_schema() {
    let registry = super::personal_tools(None);
    let ctx = ctx().await;
    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({"action": "save", "subject": "alex", "content": "likes morning meetings"}),
        )
        .await;
    assert!(out.contains("Remembered"), "{out}");
}

#[tokio::test]
async fn a_duplicate_tool_name_does_not_replace_the_first() {
    use std::sync::Arc;

    use serde_json::Value;

    fn fixed(name: &str, answer: &str) -> jeeves_tools::Tool {
        let answer = answer.to_string();
        jeeves_tools::Tool {
            name: name.to_string(),
            description: "for the test".to_string(),
            input_schema: serde_json::json!({"type": "object", "properties": {}}),
            handler: Arc::new(move |_ctx: jeeves_tools::ToolCtx, _args: Value| {
                let answer = answer.clone();
                Box::pin(async move { Ok(answer) })
                    as std::pin::Pin<
                        Box<dyn std::future::Future<Output = anyhow::Result<String>> + Send>,
                    >
            }),
        }
    }

    let mut registry = jeeves_tools::ToolRegistry::new();
    registry.register(fixed("dup", "the first one"));
    registry.register(fixed("dup", "the second one"));

    assert_eq!(
        registry
            .names()
            .iter()
            .filter(|name| **name == "dup")
            .count(),
        1,
        "there should be exactly one"
    );
    let out = registry
        .execute(ctx().await, "dup", serde_json::json!({}))
        .await;
    assert_eq!(
        out, "the first one",
        "the first one is kept and the second refused"
    );
}

#[tokio::test]
async fn reading_a_memory_page_carries_its_sources() {
    let ctx = ctx().await;
    let bundle = jeeves_memory::bundle::Bundle::new(&ctx.home);
    let (fact, _) = ctx
        .facts
        .add(
            "Alex",
            "Alice likes the seven o'clock meeting.",
            "user",
            "user",
        )
        .await
        .unwrap();
    jeeves_memory::mirror::mirror_facts(&ctx.facts, &bundle)
        .await
        .unwrap();
    let mut page = bundle.read("alex").unwrap().unwrap();
    page.sources.push("ledger:s1/t3".into());
    bundle.write(&page).expect("write the page");

    let registry = super::personal_tools(None);
    let out = registry
        .execute(
            ctx.clone(),
            "read_page",
            serde_json::json!({"kind": "memory", "name": "alex"}),
        )
        .await;
    assert!(out.contains("Alex"), "{out}");
    assert!(out.contains("the seven o'clock meeting"), "{out}");
    assert!(
        out.contains("fact:1"),
        "the source has to come along: {out}"
    );

    ctx.facts.delete(fact.id).await.unwrap();
    let stale = registry
        .execute(
            ctx.clone(),
            "read_page",
            serde_json::json!({"kind": "memory", "name": "alex"}),
        )
        .await;
    assert!(stale.contains("excluded from recall"), "{stale}");
    assert!(!stale.contains("seven o'clock"), "{stale}");
    let missing = registry
        .execute(
            ctx,
            "read_page",
            serde_json::json!({"kind": "memory", "name": "nobody"}),
        )
        .await;
    assert!(missing.contains("has no page \"nobody\""), "{missing}");
}

#[test]
fn deferred_hides_the_shelf_until_find_tools_opens_it() {
    let mut view = super::personal_tools(None).session_view();
    let activate = view.configure_discovery("deferred", &[]).unwrap();
    let names = |registry: &ToolRegistry| -> Vec<String> {
        registry
            .schemas()
            .into_iter()
            .map(|schema| schema.name)
            .collect()
    };

    assert!(
        !names(&view).contains(&"send_message".to_string()),
        "a tool not activated under deferred must not enter the request"
    );
    for hidden in ["memory", "read_page", "schedule_job"] {
        assert!(!names(&view).contains(&hidden.to_string()));
    }
    for always in ["find_tools", "glob", "grep", "read_file"] {
        assert!(
            names(&view).contains(&always.to_string()),
            "{always} is an always-on tool and must not be hidden"
        );
    }

    let before_miss = names(&view);
    assert!(activate("qzx_no_such_capability_x91").is_empty());
    assert_eq!(names(&view), before_miss);

    let mut other = view.session_view();
    let activate_other = other.configure_discovery("deferred", &[]).unwrap();
    assert_eq!(activate_other("memory"), ["memory"]);
    assert_eq!(activate_other("memory"), ["memory"]);
    assert!(!names(&other).contains(&"read_page".to_string()));
    assert_eq!(names(&view), before_miss);

    let opened = activate("draft");
    assert_eq!(
        opened,
        vec!["send_message".to_string()],
        "the query has to land on the target's description only"
    );
    assert!(
        names(&view).contains(&"send_message".to_string()),
        "once opened, it should appear in the tool table next round"
    );
}

#[test]
fn discovery_can_open_authorized_names_together_without_partial_activation() {
    let mut view = super::personal_tools(None).without("send_message");
    let activate = view.configure_discovery("deferred", &[]).unwrap();
    let catalog = |v: &ToolRegistry| {
        v.schemas()
            .into_iter()
            .find(|s| s.name == "find_tools")
            .unwrap()
            .description
    };
    assert!(catalog(&view).contains("read_page"));
    assert!(!catalog(&view).contains("send_message"));
    let before = view.schemas();
    assert!(activate("memory, send_message").is_empty());
    assert_eq!(before, view.schemas());
    assert_eq!(activate("memory, read_page"), ["memory", "read_page"]);
    assert!(!catalog(&view).contains("read_page"));
}

#[test]
fn context_readers_use_the_current_grant_and_do_not_activate_the_next_turn() {
    let mut view = super::personal_tools(None).session_view();
    let visible = |v: &ToolRegistry| v.schemas().iter().any(|s| s.name == "read_page");
    view.configure_discovery("deferred", &["read_page"]);
    assert!(visible(&view));
    let mut restricted = view.without("read_page");
    let find = restricted
        .configure_discovery("deferred", &["read_page"])
        .unwrap();
    assert!(!visible(&restricted));
    assert!(find("read_page").is_empty());
    view.configure_discovery("deferred", &[]);
    assert!(!visible(&view));
}

#[test]
fn discovery_keeps_fully_visible_views_complete() {
    let mut view = super::personal_tools(None).session_view();
    assert!(view.configure_discovery("deferred", &[]).is_some());
    let mut restricted = view.without("find_tools");
    assert!(restricted.configure_discovery("deferred", &[]).is_none());
    assert_eq!(restricted.schemas().len(), restricted.names().len());
    assert!(view.configure_discovery("eager", &[]).is_none());
    assert_eq!(view.schemas().len(), view.names().len());

    let mut core = ToolRegistry::new();
    core.register(handlers::find_tools());
    assert!(core.configure_discovery("deferred", &[]).is_none());
}

#[tokio::test]
async fn schedule_job_writes_the_declaration_into_home() {
    let registry = super::personal_tools(None);
    let ctx = ctx().await;

    let out = registry
        .execute(
            ctx.clone(),
            "schedule_job",
            json!({"name": "morning-news", "cron": "0 8 * * 1-5", "prompt": "give me a tech briefing"}),
        )
        .await;
    assert!(out.contains("saved"), "{out}");
    assert!(
        out.contains("Next run"),
        "a human has to be told when it runs: {out}"
    );
    assert!(
        out.contains("Runtime"),
        "who triggers it has to be clear, or it looks as if it is already scheduled: {out}"
    );
    assert!(
        !ctx.home.join("schedules.json").exists(),
        "the declaration lives in the state database, not in a file"
    );

    let listed = registry
        .execute(ctx.clone(), "list_schedules", json!({}))
        .await;
    assert!(listed.contains("morning-news"), "{listed}");

    let gone = registry
        .execute(
            ctx.clone(),
            "cancel_schedule",
            json!({"name": "morning-news"}),
        )
        .await;
    assert!(gone.contains("deleted"), "{gone}");
    let after = registry
        .execute(ctx.clone(), "list_schedules", json!({}))
        .await;
    assert!(after.contains("No scheduled jobs yet"), "{after}");
}

#[tokio::test]
async fn a_run_at_job_is_saved_as_a_one_shot_and_listed_with_its_time() {
    let registry = super::personal_tools(None);
    let ctx = ctx().await;
    let when = (chrono::Local::now().naive_local() + chrono::TimeDelta::days(1))
        .format("%Y-%m-%d %H:%M")
        .to_string();

    let out = registry
        .execute(
            ctx.clone(),
            "schedule_job",
            json!({"name": "dentist", "run_at": when, "prompt": "remind me to leave for the dentist"}),
        )
        .await;
    assert!(out.contains(&format!("once at {when}")), "{out}");
    assert!(out.contains("removed after it runs"), "{out}");
    assert!(
        !out.contains("Next run"),
        "a one-shot job has no cron next run: {out}"
    );

    let listed = registry
        .execute(ctx.clone(), "list_schedules", json!({}))
        .await;
    assert!(
        listed.contains(&format!("dentist · once at {when}")),
        "{listed}"
    );

    let past = registry
        .execute(
            ctx.clone(),
            "schedule_job",
            json!({"name": "late", "run_at": "2020-01-01 09:00", "prompt": "too late"}),
        )
        .await;
    assert!(past.starts_with("Error"), "{past}");
    assert!(past.contains("already passed"), "{past}");
}

#[tokio::test]
async fn a_bad_cron_comes_back_as_a_sentence() {
    let registry = super::personal_tools(None);
    let ctx = ctx().await;

    let error = registry
        .execute(
            ctx.clone(),
            "schedule_job",
            json!({"name": "x", "cron": "0 8 * *", "prompt": "y"}),
        )
        .await;
    assert!(error.starts_with("Error"), "{error}");
    assert!(error.contains("five fields"), "{error}");
    let listed = registry
        .execute(ctx.clone(), "list_schedules", json!({}))
        .await;
    assert!(
        listed.contains("No scheduled jobs yet"),
        "nothing may be left behind when it is refused: {listed}"
    );
}

#[test]
fn every_builtin_tool_declares_a_schema_it_can_honour() {
    const JSON_TYPES: &[&str] = &[
        "object", "array", "string", "number", "integer", "boolean", "null",
    ];
    let registry = super::personal_tools(None);
    let names = registry.names();
    assert!(!names.is_empty(), "the tool list must not be empty");

    let mut seen = std::collections::BTreeSet::new();
    for name in &names {
        assert!(
            seen.insert(name.to_string()),
            "the tool name is duplicated: {name} — register would overwrite silently"
        );
        let tool = registry
            .get(name)
            .expect("every tool in names() has to be retrievable");
        assert!(
            tool.description.trim().len() > 4,
            "{name}'s description is empty or too short — that sentence is how the model decides whether to use it"
        );
        let schema = &tool.input_schema;
        assert_eq!(
            schema["type"], "object",
            "{name}'s schema has to be type=object at the top"
        );
        let properties = schema["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("{name} has no properties"));
        if let Some(required) = schema["required"].as_array() {
            for field in required {
                let field = field.as_str().expect("required must hold strings");
                assert!(
                    properties.contains_key(field),
                    "{name} lists {field} in required but not in properties — the model can never fill it in right"
                );
            }
        }
        let declared = schema["type"].as_str().expect("type is a string");
        assert!(
            JSON_TYPES.contains(&declared),
            "{name}'s type is {declared}"
        );

        for (field, spec) in properties {
            let Some(kind) = spec["type"].as_str() else {
                assert!(
                    !spec.is_null(),
                    "{name}.{field} carries no type information, so the model cannot fill it in"
                );
                continue;
            };
            assert!(
                JSON_TYPES.contains(&kind),
                "{name}.{field} is typed {kind}, which is not a JSON type name"
            );
        }
    }
}

#[tokio::test]
async fn readonly_drops_the_exclusive_tools_and_nothing_else() {
    let mut registry = super::personal_tools(None);
    let mut exclusive = jeeves_tools::handlers::find_tools();
    exclusive.name = "pretend_write".to_string();
    registry.register_exclusive(exclusive);

    let read_only = registry.readonly();
    assert!(
        read_only.get("pretend_write").is_none(),
        "an exclusive tool has to be taken away"
    );
    assert!(
        !read_only.is_exclusive("pretend_write"),
        "once taken away it must not count as a barrier"
    );
    assert!(
        read_only.get("read_file").is_some() && read_only.get("glob").is_some(),
        "not one read-only tool may go missing"
    );
    assert!(
        registry.get("pretend_write").is_some(),
        "the original table must not change: readonly() copies"
    );
    assert!(
        read_only.names().len() + 1 == registry.names().len(),
        "the one missing is exactly the exclusive tool"
    );
}

fn typed_tool() -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    registry.register(Tool {
        name: "typed".to_string(),
        description: "echoes its arguments".to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "count": {"type": "integer"},
                "flag": {"type": "boolean"},
                "items": {"type": "array", "items": {"type": "string"}},
                "label": {"type": "string"}
            },
            "required": ["count"]
        }),
        handler: Arc::new(|_ctx: ToolCtx, args: serde_json::Value| {
            Box::pin(async move { Ok(format!("ran with {args}")) })
        }),
    });
    registry
}

#[tokio::test]
async fn scalars_sent_as_strings_are_parsed_to_the_schema_types() {
    let out = typed_tool()
        .execute(
            ctx().await,
            "typed",
            json!({"count": "5", "flag": "true", "items": "[\"a\",\"b\"]", "label": "7"}),
        )
        .await;
    assert_eq!(
        out, r#"ran with {"count":5,"flag":true,"items":["a","b"],"label":"7"}"#,
        "a string property keeps its string: {out}"
    );
}

#[tokio::test]
async fn a_string_that_is_not_the_declared_type_is_still_rejected() {
    for count in [json!("abc"), json!("1.5"), json!("[1]")] {
        let out = typed_tool()
            .execute(ctx().await, "typed", json!({ "count": count }))
            .await;
        assert!(
            out.starts_with("Error: the arguments do not match the typed schema"),
            "{count}: {out}"
        );
    }
}

#[tokio::test]
async fn a_number_for_a_string_property_is_not_coerced() {
    let out = typed_tool()
        .execute(ctx().await, "typed", json!({"count": 1, "label": 7}))
        .await;
    assert!(out.contains("schema") && out.contains("label"), "{out}");
}

fn named_tools(names: &[&str]) -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    for name in names {
        let label = name.to_string();
        registry.register(Tool {
            name: name.to_string(),
            description: "reports its own name".to_string(),
            input_schema: json!({"type": "object"}),
            handler: Arc::new(move |_ctx: ToolCtx, _args: serde_json::Value| {
                let label = label.clone();
                Box::pin(async move { Ok(format!("ran {label}")) })
            }),
        });
    }
    registry
}

#[tokio::test]
async fn a_tool_name_in_another_spelling_runs_the_registered_tool() {
    let registry = named_tools(&["read_file", "grep"]);
    for spelled in [
        "ReadFile",
        "readFile",
        "READ_FILE",
        "read-file",
        "read file",
        "read_file_tool",
        "read_file\" parameter=\"path",
    ] {
        let out = registry.execute(ctx().await, spelled, json!({})).await;
        assert_eq!(out, "ran read_file", "{spelled}: {out}");
    }
}

#[tokio::test]
async fn a_tool_name_that_is_not_a_spelling_variant_stays_unknown() {
    let registry = named_tools(&["read_file"]);
    for name in ["write_file", "reed_file", "tool", "\"read_file"] {
        let out = registry.execute(ctx().await, name, json!({})).await;
        assert!(out.starts_with("Error: no tool named"), "{name}: {out}");
    }
}

#[tokio::test]
async fn a_tool_name_matching_two_tools_is_not_repaired() {
    let registry = named_tools(&["read_file", "read-file-tool"]);
    let out = registry.execute(ctx().await, "ReadFile", json!({})).await;
    assert!(out.starts_with("Error: no tool named 'ReadFile'"), "{out}");
}

struct SkillBroker {
    answer: ApprovalOutcome,
    seen: std::sync::Mutex<Vec<ApprovalRequest>>,
}

impl ApprovalBroker for SkillBroker {
    fn request(&self, request: ApprovalRequest) -> ApprovalFut {
        self.seen.lock().expect("lock").push(request);
        let answer = self.answer;
        Box::pin(async move { answer })
    }
}

#[tokio::test]
async fn an_approved_foreground_command_has_its_own_deadline() {
    use jeeves_tools::exec::{ExecPolicy, run_command, sandbox_available};

    if !sandbox_available() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let cwd = work.path().canonicalize().unwrap();
    let policy = ExecPolicy {
        timeout_secs: 10,
        approval: true,
        ..Default::default()
    };
    let mut registry = ToolRegistry::new();
    registry.register_exclusive(run_command(policy, Some(1)));
    let mut ctx = ctx().await;
    ctx.cwd = Some(cwd.clone());
    let args = json!({
        "command": "printf started; touch started.txt; sleep 2; touch finished.txt"
    });
    let denied = registry
        .execute(ctx.clone(), "run_command", args.clone())
        .await;
    assert!(denied.starts_with("Error:"), "{denied}");
    assert!(!cwd.join("started.txt").exists());

    let broker = Arc::new(SkillBroker {
        answer: ApprovalOutcome::Approved,
        seen: Default::default(),
    });
    ctx.approval = Some(broker.clone());
    let output = registry.execute(ctx, "run_command", args).await;
    assert_eq!(broker.seen.lock().unwrap().len(), 1);
    assert!(output.contains("exceeded 1 seconds"), "{output}");
    assert!(output.contains("partial output before timeout"), "{output}");
    assert!(output.contains("started"), "{output}");
    assert!(cwd.join("started.txt").exists());
    assert!(!cwd.join("finished.txt").exists());
}

#[tokio::test]
async fn a_denied_skill_write_shows_the_full_draft_and_touches_no_disk() {
    let registry = super::personal_tools(None);
    let broker = Arc::new(SkillBroker {
        answer: ApprovalOutcome::Denied,
        seen: std::sync::Mutex::new(Vec::new()),
    });
    let mut ctx = ctx().await;
    ctx.approval = Some(broker.clone());

    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({
                "action": "create_skill", "name": "draft-skill",
                "description": "a draft for the person to review",
                "body": "step one\nstep two"
            }),
        )
        .await;
    assert!(out.contains("denied"), "{out}");
    assert!(!ctx.home.join("skills/draft-skill").exists());

    let seen = broker.seen.lock().expect("lock");
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].tool, "memory/create_skill");
    assert!(seen[0].args_preview.contains("---\nname: draft-skill\n"));
    assert!(seen[0].args_preview.contains("step one\nstep two"));
    assert!(seen[0].remember.is_none());
}

#[tokio::test]
async fn a_skill_write_with_nobody_to_ask_is_refused() {
    let registry = super::personal_tools(None);
    let ctx = ctx().await;
    let out = registry
        .execute(
            ctx.clone(),
            "memory",
            json!({
                "action": "create_skill", "name": "no-approver",
                "description": "nobody can answer", "body": "steps"
            }),
        )
        .await;
    assert!(out.contains("nobody can answer"), "{out}");
    assert!(!ctx.home.join("skills/no-approver").exists());
}

#[tokio::test]
async fn view_only_registry_refuses_browser_writes_before_approval() {
    let mut registry = ToolRegistry::new();
    registry.set_browser_view_only();
    let mut ctx = ctx().await;
    for kind in ["click", "fill"] {
        let args = json!({"kind": kind, "observationId": "e1"});
        let result = registry.admit_call(&mut ctx, "browser_act", &args).await;
        assert!(result.is_err(), "{kind} should be refused");
        assert!(
            result.expect_err("refused").contains("view-only"),
            "the refusal must explain why"
        );
        let batch = json!({"steps":[
            {"kind":"navigate","observationId":"e1","url":"https://example.com"},
            {"kind":kind,"observationId":"e1","reference":"e1","expectedName":"Name"}
        ]});
        let result = registry.admit_call(&mut ctx, "browser_batch", &batch).await;
        assert!(result.is_err(), "batch with {kind} should be refused");
        assert!(result.expect_err("refused").contains("view-only"));
    }
}

#[tokio::test]
async fn view_only_registry_allows_browser_navigation_and_scroll() {
    let mut registry = ToolRegistry::new();
    registry.set_browser_view_only();
    let mut ctx = ctx().await;
    for kind in ["navigate", "scroll"] {
        let args = json!({"kind": kind, "observationId": "e1"});
        assert!(
            registry
                .admit_call(&mut ctx, "browser_act", &args)
                .await
                .is_ok(),
            "{kind} should pass the view-only gate"
        );
        let batch = json!({"steps":[{"kind":kind,"observationId":"e1"}]});
        assert!(
            registry
                .admit_call(&mut ctx, "browser_batch", &batch)
                .await
                .is_ok(),
            "batch with {kind} should pass the view-only gate"
        );
    }
}

#[tokio::test]
async fn view_only_is_inherited_by_registry_copies() {
    let mut parent = ToolRegistry::new();
    parent.set_browser_view_only();
    let child = parent.without("delegate_task");
    let mut ctx = ctx().await;
    let args = json!({"kind": "click", "observationId": "e1"});
    assert!(
        child
            .admit_call(&mut ctx, "browser_act", &args)
            .await
            .is_err()
    );
}

#[test]
fn computer_act_schema_requires_a_lease() {
    let tool = jeeves_computer_use::window_tools::computer_act();
    let required = tool
        .input_schema
        .get("required")
        .and_then(|value| value.as_array())
        .expect("computer_act required fields");
    assert!(
        required.iter().any(|name| name.as_str() == Some("lease")),
        "a stale lease must fail before a desktop action is dispatched"
    );
}

#[tokio::test]
async fn computer_tools_without_a_host_say_so_instead_of_panicking() {
    let mut registry = ToolRegistry::new();
    registry.register_exclusive(jeeves_computer_use::window_tools::computer_observe());
    registry.register_exclusive(jeeves_computer_use::window_tools::computer_act());
    let ctx = ctx().await;
    let observed = registry
        .execute(ctx.clone(), "computer_observe", json!({}))
        .await;
    assert!(observed.contains("No desktop window"), "{observed}");
    let acted = registry
        .execute(
            ctx,
            "computer_act",
            json!({"observationId":"o1","lease":{"leaseId":"fixture","epoch":1},"elementId":1,"action":"click"}),
        )
        .await;
    assert!(acted.contains("No desktop window"), "{acted}");
}

#[tokio::test]
async fn read_page_respects_explicit_skill_selection_for_one_turn() {
    use jeeves_memory::skills::{SkillLoader, install_from_text};
    let ctx = ctx().await;
    let registry = super::personal_tools(None);
    install_from_text(&ctx.home, "---\nname: personal\ndescription: Private steps\nallow-model-invocation: false\n---\nfull personal procedure").unwrap();
    let loader = SkillLoader::for_home(&ctx.home);
    let args = json!({"kind":"skill","name":"personal"});
    assert!(loader.hits("private steps").section.is_empty());
    let hits = loader.hits_capped("apply $personal", 1);
    assert!(!hits.section.contains("full personal procedure"));
    let mut turn = registry.clone();
    jeeves_memory::tool::bind_explicit_skills(&mut turn, hits.explicit_bodies);
    assert!(
        turn.execute(ctx.clone(), "read_page", args.clone())
            .await
            .contains("full personal procedure")
    );
    assert!(
        !registry
            .execute(ctx, "read_page", args)
            .await
            .contains("full personal procedure")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn local_source_view_reads_only_the_frozen_exact_paths() {
    use jeeves_tools::source_scope::LocalSources;
    use std::fs;

    let directory = tempfile::tempdir().unwrap();
    let work = directory.path().join("work");
    fs::create_dir(&work).unwrap();
    fs::write(work.join("approved.txt"), "frozen body").unwrap();
    fs::write(directory.path().join("private.txt"), "outside canary").unwrap();
    std::os::unix::fs::symlink(directory.path().join("private.txt"), work.join("link.txt"))
        .unwrap();
    fs::hard_link(directory.path().join("private.txt"), work.join("hard.txt")).unwrap();

    let scope = |path: &str| jeeves_protocol::LocalSourceScope {
        source_paths: vec![path.to_owned()],
        output_path: None,
        verify_quotes: None,
    };
    for path in ["../private.txt", "link.txt", "hard.txt"] {
        assert!(LocalSources::bind(&work, &scope(path)).is_err(), "{path}");
    }
    let sources = LocalSources::bind(&work, &scope("approved.txt")).unwrap();
    fs::write(work.join("approved.txt"), "modified after admission").unwrap();
    let view = sources.tools(&super::personal_tools(None)).unwrap();
    assert_eq!(view.names(), ["glob", "read_file"]);
    let ctx = ctx().await;
    assert_eq!(
        view.execute(ctx.clone(), "read_file", json!({"path":"approved.txt"}))
            .await,
        "frozen body"
    );
    assert!(
        view.execute(ctx, "read_file", json!({"path":"link.txt"}))
            .await
            .contains("outside the owner's local source scope")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn local_source_view_can_find_evidence_in_a_large_authorized_snapshot() {
    use jeeves_tools::source_scope::LocalSources;

    let directory = tempfile::tempdir().unwrap();
    let work = directory.path();
    let source = work.join("ledger.csv");
    let row = "UNRELATED,2026-02,warehouse,40\n";
    let prefix = row.repeat(jeeves_tools::fs::READ_MAX_BYTES / row.len() + 1);
    let evidence = "TARGET,2026-09,warehouse,72";
    std::fs::write(&source, format!("{prefix}{evidence}\n")).unwrap();
    let scope = jeeves_protocol::LocalSourceScope {
        source_paths: vec!["ledger.csv".into()],
        output_path: None,
        verify_quotes: None,
    };
    let sources = LocalSources::bind(work, &scope).unwrap();
    std::fs::write(&source, "live bytes have changed").unwrap();
    let view = sources.tools(&super::personal_tools(None)).unwrap();
    let ctx = ctx().await;
    let first = view
        .execute(ctx.clone(), "read_file", json!({"path":"ledger.csv"}))
        .await;
    assert!(
        first.contains("offset=") && !first.contains(evidence),
        "{first}"
    );
    let found = view
        .execute(
            ctx.clone(),
            "read_file",
            json!({"path":"ledger.csv", "query":"TARGET"}),
        )
        .await;
    assert!(
        found.contains(evidence) && !found.contains("UNRELATED"),
        "{found}"
    );
    let last = prefix.lines().count() + 1;
    let page = view
        .execute(
            ctx.clone(),
            "read_file",
            json!({"path":"ledger.csv","offset":last,"limit":1}),
        )
        .await;
    assert!(
        page.contains(evidence) && !page.contains("UNRELATED"),
        "{page}"
    );
    let ungranted = view
        .execute(
            ctx,
            "read_file",
            json!({"path":"private.csv","query":"TARGET"}),
        )
        .await;
    assert!(
        ungranted.contains("outside the owner's local source scope"),
        "{ungranted}"
    );
}
