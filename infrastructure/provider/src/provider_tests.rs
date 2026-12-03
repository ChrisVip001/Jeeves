//! Round-trip tests for the wire formats.
//!
//! No network — the conversion functions are pure; fixed response bodies are fed directly.
//! Real network behavior is covered by smoke/integration tests.

use serde_json::{Value, json};

use super::anthropic::{parse_message, stop_reason};
use super::openai::{from_openai, to_openai};
use crate::{ContentBlock, CreateRequest, Message, Role, StopReason, ToolSchema, Usage};

#[test]
fn anthropic_parse_handles_text_and_tool_use() {
    let body = json!({
        "content": [
            {"type": "text", "text": "let me check"},
            {"type": "tool_use", "id": "tu_1", "name": "save_note",
             "input": {"subject": "alex", "content": "likes mornings"}}
        ],
        "stop_reason": "tool_use",
        "usage": {"input_tokens": 100, "output_tokens": 40}
    });

    let response = parse_message(&body).expect("parses");
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(
        response.usage,
        Usage {
            input_tokens: 100,
            output_tokens: 40,
            prompt_tokens: 100,
            ..Usage::default()
        }
    );
    assert_eq!(response.tool_uses().len(), 1);
    let (id, name, input) = response.tool_uses()[0];
    assert_eq!((id, name), ("tu_1", "save_note"));
    assert_eq!(input["subject"], "alex");
    assert_eq!(response.text(), "let me check");
}

#[test]
fn anthropic_parse_survives_missing_usage() {
    let body = json!({"content": [{"type": "text", "text": "hi"}]});
    let response = parse_message(&body).expect("parse");
    assert_eq!(
        response.usage,
        Usage {
            incomplete: true,
            ..Usage::default()
        }
    );
    let explicit_zero = json!({"content": [], "usage": {"input_tokens":0, "output_tokens":0}});
    assert_eq!(
        parse_message(&explicit_zero).unwrap().usage,
        Usage::default()
    );
    assert_eq!(response.stop_reason, StopReason::EndTurn);
}

#[test]
fn stop_reason_unknown_value_becomes_other() {
    assert_eq!(stop_reason("end_turn"), StopReason::EndTurn);
    assert_eq!(stop_reason("tool_use"), StopReason::ToolUse);
    assert_eq!(stop_reason("max_tokens"), StopReason::MaxTokens);
    assert_eq!(stop_reason("pause_turn"), StopReason::Other);
}

#[test]
fn openai_conversion_round_trips_tool_calls() {
    let request = CreateRequest {
        reasoning: Default::default(),
        cache_prefix: None,
        model: "gpt-5.5".to_string(),
        system: Some("You are Jeeves".to_string()),
        messages: vec![
            Message::user_text("remember that alex likes morning meetings"),
            Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::Text {
                        text: "fine".to_string(),
                    },
                    ContentBlock::ToolUse {
                        id: "call_1".to_string(),
                        name: "save_note".to_string(),
                        input: json!({"subject": "alex", "content": "likes mornings"}),
                        extra: None,
                    },
                ],
            },
            Message {
                role: Role::User,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "call_1".to_string(),
                    content: "saved to the facts table in .jeeves/state.db".to_string(),
                }],
            },
        ],
        tools: vec![ToolSchema {
            name: "save_note".to_string(),
            description: "remember one thing".to_string(),
            input_schema: json!({"type": "object"}),
        }],
        max_tokens: 1024,
    };

    let body = to_openai(&request);
    assert_eq!(body["model"], "gpt-5.5");
    assert_eq!(body["max_completion_tokens"], 1024);
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], "You are Jeeves");

    let assistant = &body["messages"][2];
    assert_eq!(assistant["role"], "assistant");
    assert_eq!(assistant["content"], "fine");
    assert_eq!(assistant["tool_calls"][0]["id"], "call_1");
    let arguments = assistant["tool_calls"][0]["function"]["arguments"]
        .as_str()
        .expect("arguments");
    let parsed: Value = serde_json::from_str(arguments).expect("arguments is a JSON string");
    assert_eq!(parsed["subject"], "alex");

    let tool = &body["messages"][3];
    assert_eq!(tool["role"], "tool");
    assert_eq!(tool["tool_call_id"], "call_1");

    assert_eq!(body["tools"][0]["type"], "function");
    assert_eq!(body["tools"][0]["function"]["name"], "save_note");

    let response_body = json!({
        "choices": [{"message": {
            "content": "noted.",
            "tool_calls": [{"id": "call_2", "type": "function",
                            "function": {"name": "search_memory", "arguments": "{\"query\":\"alex\"}"}}]
        }}],
        "usage": {"prompt_tokens": 50, "completion_tokens": 12}
    });
    let response = from_openai(&serde_json::to_string(&response_body).unwrap()).expect("parse");
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.usage.input_tokens, 50);
    assert_eq!(response.text(), "noted.");
    let (id, name, input) = response.tool_uses()[0];
    assert_eq!((id, name), ("call_2", "search_memory"));
    assert_eq!(input["query"], "alex");
}

#[test]
fn openai_rate_limit_error_body_becomes_api_error_not_parse_error() {
    let body = json!({"error": {"message": "Rate limit exceeded", "code": 429}});
    let error = from_openai(&serde_json::to_string(&body).unwrap()).expect_err("this should fail");
    assert!(error.to_string().contains("Rate limit"), "{error}");
}

#[test]
fn resolve_rejects_unknown_provider_with_the_list() {
    let settings = jeeves_config::Settings {
        provider: "nope".to_string(),
        ..Default::default()
    };
    let error = crate::resolve(&settings).expect_err("it should fail");
    assert!(
        error.contains("anthropic"),
        "the error should list the available providers: {error}"
    );
}

#[test]
fn local_provider_needs_no_key() {
    let settings = jeeves_config::Settings {
        provider: "ollama".to_string(),
        ..Default::default()
    };
    let resolved = crate::resolve(&settings).expect("a local provider needs no key");
    assert_eq!(resolved.provider_id, "ollama");
    assert_eq!(resolved.model, "qwen3.5:9b");
    assert_eq!(resolved.small_model, "qwen3.5:4b");
}

#[test]
fn local_provider_is_openai_wire_at_the_local_endpoint() {
    let info = crate::lookup("ollama").expect("ollama is in the catalog");
    assert_eq!(info.wire, crate::Wire::OpenAi);
    assert!(
        !info.needs_key(),
        "an empty key_env is a declaration that no key is needed"
    );
    assert_eq!(info.base_url, Some("http://127.0.0.1:11434/v1"));
}

#[test]
fn local_provider_still_honours_explicit_overrides() {
    let settings = jeeves_config::Settings {
        provider: "ollama".to_string(),
        base_url: Some("http://127.0.0.1:1234/v1".to_string()),
        model: Some("my-local-model".to_string()),
        small_model: Some("my-local-small".to_string()),
        ..Default::default()
    };
    let resolved = crate::resolve(&settings).expect("parse");
    assert_eq!(resolved.model, "my-local-model");
    assert_eq!(resolved.small_model, "my-local-small");
}

#[test]
fn a_cloud_provider_still_requires_a_key() {
    if std::env::var("ANTHROPIC_API_KEY").is_ok() {
        return;
    }
    let settings = jeeves_config::Settings {
        provider: "anthropic".to_string(),
        api_key: None,
        ..Default::default()
    };
    let error = crate::resolve(&settings).expect_err("a cloud provider without a key must fail");
    assert!(error.contains("ANTHROPIC_API_KEY"), "{error}");
}

#[test]
fn token_estimation_is_monotonic_and_never_zero_for_real_text() {
    assert_eq!(crate::tokens::estimate_text(""), 0);
    assert_eq!(
        crate::tokens::estimate_text("   "),
        0,
        "whitespace is not a token"
    );

    let short = crate::tokens::estimate_text("hello");
    let long = crate::tokens::estimate_text(
        "hello, nice weather today, let us walk in the park this afternoon",
    );
    assert!(
        short > 0,
        "real text has to come out as at least some tokens"
    );
    assert!(long > short, "longer text costs more");

    assert!(crate::tokens::estimate_text("中文测试四个字") >= 4);
}

#[test]
fn tool_declarations_cost_tokens_too() {
    let schema = ToolSchema {
        name: "save_note".to_string(),
        description: "remember something worth remembering for a long time".to_string(),
        input_schema: json!({"type": "object", "properties": {"a": {"type": "string"}}}),
    };
    assert!(crate::tokens::estimate_tools(std::slice::from_ref(&schema)) > 0);
    assert_eq!(
        crate::tokens::estimate_tools(&[]),
        0,
        "no tools means no budget taken"
    );
    let two = crate::tokens::estimate_tools(&[schema.clone(), schema.clone()]);
    let one = crate::tokens::estimate_tools(std::slice::from_ref(&schema));
    assert!(
        two > one,
        "more tools cost more — which is exactly why compaction starts earlier once MCP brings a pile"
    );
}

#[test]
fn context_overflow_is_recognised_from_the_wordings_providers_actually_use() {
    use crate::error::looks_like_context_overflow;
    assert!(looks_like_context_overflow(
        400,
        "This model's maximum context length is 200000 tokens"
    ));
    assert!(looks_like_context_overflow(
        400,
        "prompt is too long: 250000 tokens > 200000 maximum"
    ));
    assert!(
        looks_like_context_overflow(400, "the request exceeds the context length limit"),
        "a Chinese gateway words it in Chinese"
    );
    assert!(!looks_like_context_overflow(400, "invalid api key"));
    assert!(!looks_like_context_overflow(404, "context length"));
    assert!(!looks_like_context_overflow(200, "context length"));
}

async fn drain_request(socket: &mut tokio::net::TcpStream) {
    use tokio::io::AsyncReadExt;

    let mut seen: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match socket.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => {
                seen.extend_from_slice(&chunk[..read]);
                let Some(head_end) = seen.windows(4).position(|w| w == b"\r\n\r\n") else {
                    continue;
                };
                let head = String::from_utf8_lossy(&seen[..head_end]).to_lowercase();
                let want: usize = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .and_then(|value| value.trim().parse().ok())
                    .unwrap_or(0);
                if seen.len() >= head_end + 4 + want {
                    return;
                }
            }
        }
    }
}

struct Scripted {
    base_url: String,
    hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

async fn scripted(responses: Vec<(u16, &'static str)>) -> Scripted {
    use tokio::io::AsyncWriteExt;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the port");
    let addr = listener.local_addr().expect("the local address");
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = hits.clone();

    tokio::spawn(async move {
        let mut index = 0usize;
        while let Ok((mut socket, _)) = listener.accept().await {
            drain_request(&mut socket).await;
            counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

            let (status, body) = responses.get(index).copied().unwrap_or((200, "{}"));
            index += 1;
            let reason = if status == 429 {
                "Too Many Requests"
            } else {
                "OK"
            };
            let extra = if status == 429 {
                "Retry-After: 0\r\n"
            } else {
                ""
            };
            let response = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.flush().await;
        }
    });

    Scripted {
        base_url: format!("http://{addr}"),
        hits,
    }
}

fn openai_settings(server: &Scripted, retries: i32) -> jeeves_config::Settings {
    jeeves_config::Settings {
        provider: "openai".to_string(),
        api_key: Some("test-key".to_string()),
        base_url: Some(server.base_url.clone()),
        model: Some("test-model".to_string()),
        small_model: Some("test-model".to_string()),
        llm_retries: retries,
        ..Default::default()
    }
}

fn notice_sink() -> (
    std::sync::Arc<std::sync::Mutex<Vec<crate::retry::RetryNotice>>>,
    crate::retry::NoteSink,
) {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink: crate::retry::NoteSink = {
        let seen = seen.clone();
        std::sync::Arc::new(move |notice: crate::retry::RetryNotice| {
            seen.lock().expect("lock").push(notice);
        })
    };
    (seen, sink)
}

const OK_BODY: &str = r#"{"status":"completed",
                           "output":[{"type":"message","content":[{"type":"output_text","text":"done"}]}],
                           "usage":{"input_tokens":3,"output_tokens":1}}"#;

#[tokio::test]
async fn a_rate_limit_is_retried_and_announced() {
    let server = scripted(vec![
        (429, r#"{"error":{"message":"slow down"}}"#),
        (200, OK_BODY),
    ])
    .await;
    let resolved = crate::resolve(&openai_settings(&server, 2)).expect("parse");
    let (seen, sink) = notice_sink();

    let response = crate::retry::with_note_sink(
        sink,
        resolved.client.create(crate::CreateRequest {
            reasoning: Default::default(),
            cache_prefix: None,
            model: "test-model".to_string(),
            system: None,
            messages: Vec::new(),
            tools: Vec::new(),
            max_tokens: 32,
        }),
    )
    .await
    .expect("the second attempt should succeed");

    assert_eq!(response.text(), "done");
    assert_eq!(
        server.hits.load(std::sync::atomic::Ordering::Relaxed),
        2,
        "one 429 then one success"
    );
    let seen = seen.lock().expect("lock");
    assert_eq!(seen.len(), 1, "every retry owes a notification");
    assert!(seen[0].reason.contains("429"), "{:?}", seen[0]);
    assert_eq!(
        seen[0].delay_ms, 0,
        "the server's Retry-After is obeyed (here it is 0)"
    );
}

#[tokio::test]
async fn retries_can_be_switched_off() {
    let server = scripted(vec![(429, r#"{"error":{"message":"slow down"}}"#)]).await;
    let resolved = crate::resolve(&openai_settings(&server, 0)).expect("parse");
    let (seen, sink) = notice_sink();

    let error = crate::retry::with_note_sink(
        sink,
        resolved.client.create(crate::CreateRequest {
            reasoning: Default::default(),
            cache_prefix: None,
            model: "test-model".to_string(),
            system: None,
            messages: Vec::new(),
            tools: Vec::new(),
            max_tokens: 32,
        }),
    )
    .await
    .expect_err("with retries off it should fail");

    assert!(error.retryable(), "429 is the retryable kind");
    assert_eq!(server.hits.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert!(
        seen.lock().expect("lock").is_empty(),
        "no retry, no notification"
    );
}

#[tokio::test]
async fn a_client_error_is_not_retried() {
    let server = scripted(vec![(400, r#"{"error":{"message":"bad key"}}"#)]).await;
    let resolved = crate::resolve(&openai_settings(&server, 3)).expect("parse");
    let (seen, sink) = notice_sink();

    let error = crate::retry::with_note_sink(
        sink,
        resolved.client.create(crate::CreateRequest {
            reasoning: Default::default(),
            cache_prefix: None,
            model: "test-model".to_string(),
            system: None,
            messages: Vec::new(),
            tools: Vec::new(),
            max_tokens: 32,
        }),
    )
    .await
    .expect_err("400 has to be reported as it is");

    assert!(!error.retryable(), "400 is not a retryable kind");
    assert_eq!(
        server.hits.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "it must not retry at all"
    );
    assert!(seen.lock().expect("lock").is_empty());
}

#[test]
fn only_transient_failures_are_retryable() {
    use crate::error::ProviderError;
    let http = |status| ProviderError::from_http(status, "{}".to_string());
    assert!(
        http(429).retryable(),
        "a rate limit is the textbook retryable case"
    );
    assert!(http(500).retryable());
    assert!(http(503).retryable());
    assert!(!http(400).retryable());
    assert!(!http(401).retryable());
    assert!(!http(404).retryable());
    assert!(!ProviderError::Api("x".to_string()).retryable());
    assert!(!ProviderError::Parse("x".to_string()).retryable());
    assert!(
        !ProviderError::ContextOverflow {
            status: 400,
            body: "maximum context length".to_string()
        }
        .retryable()
    );
}

#[test]
fn built_in_catalog_matches_the_static_table() {
    let catalog = crate::catalog::Catalog::built_in();
    assert_eq!(catalog.entries().len(), crate::PROVIDERS.len());
    assert!(catalog.lookup("deepseek").is_some());
    assert!(catalog.lookup("ollama").is_some());
}

#[test]
fn reasoning_providers_use_their_native_wires() {
    let catalog = crate::catalog::Catalog::built_in();
    assert_eq!(
        catalog.lookup("deepseek").expect("deepseek").wire,
        crate::Wire::DeepSeek
    );
    assert_eq!(
        catalog.lookup("xai").expect("xai").wire,
        crate::Wire::Responses
    );
    assert_eq!(
        catalog.lookup("openai").expect("openai").wire,
        crate::Wire::Responses
    );
}

#[test]
fn cloud_defaults_have_exact_output_limits() {
    let catalog = crate::catalog::Catalog::built_in();
    for provider in catalog
        .entries()
        .iter()
        .filter(|provider| provider.needs_key())
    {
        for model in [&provider.model, provider.small_model.as_ref().unwrap()] {
            assert!(
                provider.model_output_limits.contains_key(model),
                "{} has no output limit for {model}",
                provider.id
            );
        }
    }
    assert_eq!(catalog.output_ceiling("openai", "gpt-6.2-sol", 0), 128_000);
    assert_eq!(catalog.output_ceiling("gemini", "gemini-4-neon", 0), 65_536);
}

#[test]
fn opencode_plans_use_their_own_inference_endpoints_and_limits() {
    let catalog = crate::catalog::Catalog::built_in();
    let zen = catalog.lookup("opencode_zen").unwrap();
    let go = catalog.lookup("opencode_go").unwrap();
    assert_eq!(zen.model, "deepseek-v4.1-flash-free");
    assert_eq!(go.model, "deepseek-v4.1-flash");
    assert_eq!(
        zen.base_url.as_deref(),
        Some("https://opencode.ai/inference/openai/v1")
    );
    assert_eq!(
        go.base_url.as_deref(),
        Some("https://opencode.ai/inference/go/openai/v1")
    );
    assert_eq!(catalog.output_ceiling(&zen.id, &zen.model, 0), 32_000);
    assert_eq!(catalog.output_ceiling(&go.id, &go.model, 0), 256_000);
}

#[test]
fn load_without_an_override_file_is_built_in() {
    let dir = tempfile::tempdir().expect("temp dir");
    let catalog = crate::catalog::Catalog::load(dir.path());
    assert_eq!(catalog.entries().len(), crate::PROVIDERS.len());
}

#[test]
fn output_ceiling_uses_exact_catalog_entries_and_operator_limits() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("models-catalog.json"),
        r#"[{"id":"openai","model_output_limits":{"company-model":6144}},{"id":"ollama","model_output_limits":{"qwen3:8b":8192}}]"#,
    )
    .unwrap();
    let catalog = crate::catalog::Catalog::load(home.path());
    assert_eq!(catalog.output_ceiling("openai", "gpt-4.1-mini", 0), 32_768);
    assert_eq!(catalog.output_ceiling("openai", "company-model", 0), 6_144);
    assert_eq!(catalog.output_ceiling("ollama", "qwen3:8b", 4_096), 4_096);
    assert_eq!(catalog.output_ceiling("ollama", "qwen3:8b", 20_000), 8_192);
    assert_eq!(catalog.output_ceiling("ollama", "company-model", 0), 32_000);
}

#[test]
fn load_patches_an_existing_provider_without_adding_a_row() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(
        dir.path().join("models-catalog.json"),
        r#"[{"id":"deepseek","context_window":999999}]"#,
    )
    .expect("write the catalog file");
    let catalog = crate::catalog::Catalog::load(dir.path());
    let deepseek = catalog.lookup("deepseek").expect("still there");
    assert_eq!(deepseek.context_window, 999_999);
    let built_in = crate::lookup("deepseek").expect("deepseek is in the built-in table");
    assert_eq!(deepseek.model, built_in.model);
    assert_eq!(deepseek.wire, built_in.wire);
    assert_eq!(catalog.entries().len(), crate::PROVIDERS.len());
}

#[test]
fn load_appends_a_keyless_custom_provider_and_resolves_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(
        dir.path().join("models-catalog.json"),
        r#"[{"id":"mybox","wire":"openai","model":"qwen3:8b","base_url":"http://127.0.0.1:9/v1"}]"#,
    )
    .expect("write the catalog file");
    let catalog = crate::catalog::Catalog::load(dir.path());
    let entry = catalog
        .lookup("mybox")
        .expect("the custom provider was added");
    assert!(
        !entry.needs_key(),
        "no key_env means a local, keyless provider"
    );
    assert_eq!(
        entry.small_model.as_deref(),
        Some("qwen3:8b"),
        "a missing small_model falls back to the main model"
    );
    let settings = jeeves_config::Settings {
        provider: "mybox".to_string(),
        ..Default::default()
    };
    let resolved = crate::resolve_with(&settings, &catalog).expect("it resolves");
    assert_eq!(resolved.context_window, crate::DEFAULT_CONTEXT_WINDOW);
    assert_eq!(resolved.model, "qwen3:8b");
}

#[test]
fn load_skips_broken_rows_and_survives_broken_json() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(
        dir.path().join("models-catalog.json"),
        r#"[{"id":"half","wire":"openai"},{"id":"deepseek","context_window":1}]"#,
    )
    .expect("write the catalog file");
    let catalog = crate::catalog::Catalog::load(dir.path());
    assert!(
        catalog.lookup("half").is_none(),
        "a new line without a model is skipped"
    );
    assert_eq!(
        catalog
            .lookup("deepseek")
            .expect("the legal line takes effect as usual")
            .context_window,
        1
    );

    let dir2 = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir2.path().join("models-catalog.json"), "{not json")
        .expect("write the broken file");
    let catalog2 = crate::catalog::Catalog::load(dir2.path());
    assert_eq!(
        catalog2.entries().len(),
        crate::PROVIDERS.len(),
        "a bad file falls back to the built-in table instead of breaking startup"
    );
}

#[test]
fn resolve_with_an_unknown_provider_lists_catalog_ids() {
    let catalog = crate::catalog::Catalog::built_in();
    let settings = jeeves_config::Settings {
        provider: "does not exist".to_string(),
        ..Default::default()
    };
    let error = crate::resolve_with(&settings, &catalog).expect_err("it should fail");
    assert!(error.contains("Options"), "{error}");
    assert!(error.contains("deepseek"), "{error}");
}

#[test]
fn a_profile_vision_declaration_beats_the_vendor_default() {
    let catalog = crate::catalog::Catalog::built_in();
    let base = jeeves_config::Settings {
        provider: "deepseek".to_string(),
        api_key: Some("sk-test".to_string()),
        ..Default::default()
    };

    let plain = crate::resolve_with(&base, &catalog).expect("it resolves");
    assert!(
        !plain.vision,
        "no declaration follows the catalog line (deepseek is text-only by default)"
    );

    let declared = crate::resolve_with(
        &jeeves_config::Settings {
            vision: Some(true),
            ..base.clone()
        },
        &catalog,
    )
    .expect("it resolves");
    assert!(
        declared.vision,
        "this profile declares vision, so images go through"
    );

    let off = crate::resolve_with(
        &jeeves_config::Settings {
            provider: "openai".to_string(),
            api_key: Some("sk-test".to_string()),
            vision: Some(false),
            ..Default::default()
        },
        &catalog,
    )
    .expect("it resolves");
    assert!(
        !off.vision,
        "a declared false must not be overridden by the vendor default"
    );
}

#[test]
fn openai_wire_sends_images_as_data_uris_in_array_content() {
    let request = CreateRequest {
        reasoning: Default::default(),
        cache_prefix: None,
        model: "gpt-5.5".to_string(),
        system: None,
        messages: vec![Message {
            role: Role::User,
            content: vec![
                ContentBlock::Text {
                    text: "what is in this image?".to_string(),
                },
                ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: "aGVsbG8=".to_string(),
                },
            ],
        }],
        tools: Vec::new(),
        max_tokens: 100,
    };
    let body = crate::openai::to_openai(&request);
    let content = body["messages"][0]["content"].clone();
    assert!(
        content.is_array(),
        "a message with an image needs array content: {content}"
    );
    assert_eq!(content[0]["type"], "text");
    assert_eq!(content[1]["type"], "image_url");
    assert_eq!(
        content[1]["image_url"]["url"],
        "data:image/png;base64,aGVsbG8="
    );

    let plain = CreateRequest {
        reasoning: Default::default(),
        cache_prefix: None,
        model: "gpt-5.5".to_string(),
        system: None,
        messages: vec![Message::user_text("plain text")],
        tools: Vec::new(),
        max_tokens: 100,
    };
    let body = crate::openai::to_openai(&plain);
    assert_eq!(body["messages"][0]["content"], "plain text");
}

#[test]
fn anthropic_wire_wraps_images_in_a_source_object() {
    let messages = vec![Message {
        role: Role::User,
        content: vec![
            ContentBlock::Text {
                text: "look at this image".to_string(),
            },
            ContentBlock::Image {
                media_type: "image/jpeg".to_string(),
                data: "aGVsbG8=".to_string(),
            },
        ],
    }];
    let wire = crate::anthropic::anthropic_messages(&messages);
    let image = &wire[0]["content"][1];
    assert_eq!(image["type"], "image");
    assert_eq!(image["source"]["type"], "base64");
    assert_eq!(image["source"]["media_type"], "image/jpeg");
    assert_eq!(image["source"]["data"], "aGVsbG8=");
    assert_eq!(wire[0]["content"][0]["type"], "text");
}

#[test]
fn anthropic_parse_keeps_thinking_out_of_answer_text() {
    let body = json!({
        "content": [
            {"type": "thinking", "thinking": "weigh it", "signature": "sig"},
            {"type": "redacted_thinking", "data": "opaque"},
            {"type": "text", "text": "done"}
        ],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 1, "output_tokens": 1}
    });
    let response = parse_message(&body).expect("thinking blocks parse");
    assert_eq!(response.text(), "done");
    std::assert_matches!(
        &response.content[0],
        ContentBlock::Thinking { thinking, signature } if thinking == "weigh it" && signature == "sig"
    );
    let wire = crate::anthropic::anthropic_messages(&[Message {
        role: Role::Assistant,
        content: response.content,
    }]);
    assert_eq!(wire[0]["content"][0]["type"], "thinking");
    assert_eq!(wire[0]["content"][0]["signature"], "sig");
    assert_eq!(wire[0]["content"][1]["data"], "opaque");
}

#[test]
fn image_token_estimate_is_byte_based_and_clamped() {
    use crate::tokens::estimate_messages;
    let tiny = vec![Message {
        role: Role::User,
        content: vec![ContentBlock::Image {
            media_type: "image/png".to_string(),
            data: "aGk=".to_string(),
        }],
    }];
    assert_eq!(estimate_messages(&tiny), 200 + 4);

    let big = vec![Message {
        role: Role::User,
        content: vec![ContentBlock::Image {
            media_type: "image/png".to_string(),
            data: "A".repeat(8_000_000),
        }],
    }];
    assert_eq!(estimate_messages(&big), 8_000 + 4);
}

#[test]
fn thinking_content_survives_tool_rounds_without_becoming_answer_text() {
    let response=from_openai(&json!({"choices":[{"finish_reason":"tool_calls","message":{"role":"assistant","content":null,"reasoning_content":"private continuation","tool_calls":[{"id":"call","type":"function","function":{"name":"lookup","arguments":"{}"}}]}}]}).to_string()).unwrap();
    assert_eq!(response.text(), "");
    let messages = vec![Message {
        role: Role::Assistant,
        content: response.content,
    }];
    let messages = serde_json::from_str(&serde_json::to_string(&messages).unwrap()).unwrap();
    let request = CreateRequest {
        model: "test".into(),
        reasoning: Default::default(),
        cache_prefix: None,
        system: None,
        messages,
        tools: vec![],
        max_tokens: 200,
    };
    let body = to_openai(&request);
    assert_eq!(
        body["messages"][0]["reasoning_content"],
        "private continuation"
    );
    assert_eq!(body["messages"][0]["tool_calls"][0]["id"], "call");
    assert!(body["messages"][0]["content"].is_null());
}

#[test]
fn anthropic_thinking_goes_only_to_the_main_model_and_only_when_it_fits() {
    let client = crate::anthropic::Client::new("k", None, std::time::Duration::from_secs(5), 0)
        .with_thinking("big", 2048);
    let request = |model: &str, max_tokens: i32| CreateRequest {
        model: model.to_string(),
        reasoning: Default::default(),
        cache_prefix: None,
        system: None,
        messages: vec![],
        tools: vec![],
        max_tokens,
    };
    let on = client.body_for_test(&request("big", 16_384));
    assert_eq!(on["thinking"]["type"], "enabled");
    assert_eq!(on["thinking"]["budget_tokens"], 2048);
    assert!(
        client
            .body_for_test(&request("small", 16_384))
            .get("thinking")
            .is_none()
    );
    assert!(
        client
            .body_for_test(&request("big", 2048))
            .get("thinking")
            .is_none()
    );
    let tiny = crate::anthropic::Client::new("k", None, std::time::Duration::from_secs(5), 0)
        .with_thinking("big", 512);
    assert!(
        tiny.body_for_test(&request("big", 16_384))
            .get("thinking")
            .is_none()
    );
    let direct = CreateRequest {
        reasoning: crate::Reasoning::Direct,
        ..request("big", 16_384)
    };
    assert!(client.body_for_test(&direct).get("thinking").is_none());
}

#[test]
fn adaptive_anthropic_models_omit_the_legacy_thinking_budget() {
    for model in ["claude-sonnet-5-5", "MiniMax-M3.1-Flash"] {
        let client = crate::anthropic::Client::new("k", None, std::time::Duration::from_secs(5), 0)
            .with_thinking(model, 2048);
        let request = CreateRequest {
            model: model.to_string(),
            reasoning: Default::default(),
            cache_prefix: None,
            system: None,
            messages: vec![],
            tools: vec![],
            max_tokens: 16_384,
        };
        let main = client.body_for_test(&request);
        assert_eq!(main["thinking"], json!({"type": "adaptive"}));
    }
    let client = crate::anthropic::Client::new("k", None, std::time::Duration::from_secs(5), 0)
        .with_thinking("claude-sonnet-5-5", 0);
    let helper = client.body_for_test(&CreateRequest {
        model: "claude-haiku-5-5".to_string(),
        reasoning: Default::default(),
        cache_prefix: None,
        system: None,
        messages: vec![],
        tools: vec![],
        max_tokens: 700,
    });
    assert_eq!(helper["thinking"], json!({"type": "disabled"}));
    assert_eq!(helper["output_config"]["effort"], "low");
}

#[test]
fn prompt_size_counts_cached_tokens_on_every_wire() {
    use crate::Usage;
    let message = serde_json::json!({
        "stop_reason": "end_turn",
        "content": [{"type": "text", "text": "hi"}],
        "usage": {"input_tokens": 10, "output_tokens": 2,
                  "cache_read_input_tokens": 900, "cache_creation_input_tokens": 90}
    });
    let parsed = crate::anthropic::parse_message(&message).expect("parse");
    assert_eq!(parsed.usage.input_tokens, 1000);
    assert_eq!(parsed.usage.prompt_size(), 1000);
    let bare = Usage {
        input_tokens: 42,
        ..Usage::default()
    };
    assert_eq!(bare.prompt_size(), 42);
}

#[test]
fn tool_arguments_are_repaired_or_marked_for_the_model() {
    use crate::{malformed_tool_input, tool_input, tool_input_value};
    assert_eq!(tool_input(""), serde_json::json!({}));
    assert_eq!(tool_input(r#"{"a":1}"#), serde_json::json!({"a":1}));
    assert_eq!(
        tool_input(r#""{\"a\":1}""#),
        serde_json::json!({"a":1}),
        "an object encoded twice is decoded once more"
    );
    assert_eq!(
        tool_input_value(serde_json::Value::Null),
        serde_json::json!({})
    );
    let broken = tool_input(r#"{"path": "a.txt""#);
    let why = malformed_tool_input(&broken).expect("marked malformed");
    assert!(why.contains("not valid JSON"), "{why}");
    assert!(
        why.contains(r#""path": "a.txt""#),
        "the model sees what it sent: {why}"
    );
    assert!(malformed_tool_input(&tool_input("[1,2]")).is_some());
    assert!(malformed_tool_input(&serde_json::json!({"a":1})).is_none());
}

#[test]
fn retry_after_reads_milliseconds_seconds_and_dates() {
    use crate::retry::parse_retry_after;
    let now = chrono::DateTime::parse_from_rfc2822("Mon, 23 Nov 2026 08:00:00 GMT")
        .expect("date")
        .with_timezone(&chrono::Utc);
    assert_eq!(parse_retry_after(Some("1500"), Some("9"), now), Some(2));
    assert_eq!(parse_retry_after(None, Some("7"), now), Some(7));
    assert_eq!(
        parse_retry_after(None, Some("Mon, 23 Nov 2026 08:00:05 GMT"), now),
        Some(5)
    );
    assert_eq!(
        parse_retry_after(None, Some("Mon, 23 Nov 2026 07:59:00 GMT"), now),
        Some(0),
        "a date in the past means now"
    );
    assert_eq!(parse_retry_after(None, Some("soon"), now), None);
}

#[tokio::test]
async fn a_stream_that_breaks_before_any_text_is_started_again() {
    let attempts = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let (seen, sink) = notice_sink();
    let counted = attempts.clone();
    let result = crate::retry::with_note_sink(
        sink,
        crate::retry::stream_with_retries(2, std::sync::Arc::new(|_| {}), move |_text| {
            let n = counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            async move {
                if n == 0 {
                    Err(crate::ProviderError::Incomplete("cut".into()))
                } else {
                    Ok("whole")
                }
            }
        }),
    )
    .await;
    assert_eq!(result.expect("the second attempt completes"), "whole");
    assert_eq!(attempts.load(std::sync::atomic::Ordering::Relaxed), 2);
    let seen = seen.lock().expect("lock");
    assert_eq!(seen.len(), 1, "the restart is announced");
    assert!(seen[0].reason.contains("ended early"), "{:?}", seen[0]);
}

#[tokio::test]
async fn a_stream_that_breaks_after_text_was_shown_is_reported() {
    let attempts = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let counted = attempts.clone();
    let result: Result<(), _> =
        crate::retry::stream_with_retries(2, std::sync::Arc::new(|_| {}), move |text| {
            counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            async move {
                text("half an answer");
                Err(crate::ProviderError::Incomplete("cut".into()))
            }
        })
        .await;
    assert!(result.is_err());
    assert_eq!(
        attempts.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "a retry would print the text twice"
    );
}

#[tokio::test]
async fn a_malformed_stream_is_not_retried() {
    let attempts = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let counted = attempts.clone();
    let result: Result<(), _> =
        crate::retry::stream_with_retries(2, std::sync::Arc::new(|_| {}), move |_text| {
            counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            async move { Err(crate::ProviderError::Parse("not JSON".into())) }
        })
        .await;
    assert!(result.is_err());
    assert_eq!(attempts.load(std::sync::atomic::Ordering::Relaxed), 1);
}

#[test]
fn the_token_cache_matches_the_estimate_and_encodes_only_new_messages() {
    let mut history = vec![crate::Message::user_text("Survey the repository.")];
    for round in 0..5 {
        history.push(crate::Message {
            role: crate::Role::Assistant,
            content: vec![crate::ContentBlock::ToolUse {
                id: format!("t{round}"),
                name: "read_file".into(),
                input: serde_json::json!({"path": format!("src/{round}.rs")}),
                extra: None,
            }],
        });
        history.push(crate::Message {
            role: crate::Role::User,
            content: vec![crate::ContentBlock::ToolResult {
                tool_use_id: format!("t{round}"),
                content: format!("contents of module {round} 模块内容"),
            }],
        });
    }
    let mut cache = crate::tokens::TokenCache::default();
    assert_eq!(
        cache.messages(&history),
        crate::tokens::estimate_messages(&history)
    );
    let first = cache.encoded();
    history.push(crate::Message::user_text("one more instruction"));
    assert_eq!(
        cache.messages(&history),
        crate::tokens::estimate_messages(&history)
    );
    assert_eq!(
        cache.encoded(),
        first + 1,
        "only the appended message is encoded"
    );

    if let crate::ContentBlock::ToolResult { content, .. } = &mut history[2].content[0] {
        *content = "[trimmed]".into();
    }
    assert_eq!(
        cache.messages(&history),
        crate::tokens::estimate_messages(&history),
        "an edited message is re-estimated, not served stale"
    );
}

#[test]
fn the_token_cache_recomputes_tools_when_the_set_changes() {
    let tool = |name: &str| crate::ToolSchema {
        name: name.into(),
        description: "Reads a file from the workspace".into(),
        input_schema: serde_json::json!({"type": "object"}),
    };
    let mut cache = crate::tokens::TokenCache::default();
    let one = vec![tool("read_file")];
    let two = vec![tool("read_file"), tool("write_file")];
    assert_eq!(cache.tools(&one), crate::tokens::estimate_tools(&one));
    assert_eq!(cache.tools(&two), crate::tokens::estimate_tools(&two));
    assert_eq!(cache.tools(&[]), 0);
}
