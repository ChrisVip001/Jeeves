//! Opt-in league matches. An external player speaks its normal messages
//! protocol over two pipes. Neither player receives a provider credential.
use super::*;
use evaluation::quoted;
use jeeves_kernel::{Exchange, Reply, Request};
use std::sync::Arc;

mod keys;

fn translate(messages: &[Value]) -> io::Result<(String, Vec<Exchange<Value>>)> {
    let mut system = String::new();
    let mut history = Vec::new();
    for msg in messages {
        let body = &msg["content"];
        let mut text = String::new();
        let mut images = Vec::new();
        if let Some(s) = body.as_str() {
            text.push_str(s);
        } else {
            for item in body.as_array().ok_or_else(|| invalid("Missing content"))? {
                match item["type"].as_str() {
                    Some("text") => {
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str(
                            item["text"]
                                .as_str()
                                .ok_or_else(|| invalid("Missing text"))?,
                        );
                    }
                    Some("image_url") => {
                        let image = item["image_url"]["url"]
                            .as_str()
                            .ok_or_else(|| invalid("Missing image"))?;
                        if !image.starts_with("data:image/jpeg;base64,")
                            && !image.starts_with("data:image/png;base64,")
                        {
                            return Err(invalid("Local images only"));
                        }
                        images.push(image);
                    }
                    _ => return Err(invalid("Unsupported content")),
                }
            }
        }
        match msg["role"].as_str() {
            Some("system") if history.is_empty() && images.is_empty() => {
                system.push_str(&text);
                system.push('\n');
            }
            Some("user")=>history.push(model::message(&text,&json!(images))),
            Some("assistant") if images.is_empty()=>history.push(Exchange {
                reply:Reply{
                    state:json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}]),
                    text:String::new(),calls:Vec::new(),usage:Default::default(),
                },
                observations:Vec::new(),
            }),
            _=>return Err(invalid("Unsupported message role"))
        }
    }
    if system.is_empty() || history.is_empty() {
        return Err(invalid("Empty request"));
    }
    Ok((system, history))
}

async fn relay(
    mut link: Bridge,
    mut conn: Connection,
    limit: &Allowance,
    preconnect: bool,
) -> io::Result<()> {
    link.send(json!({"kind":"open","model":conn.client.model_id(),"protocol":1}))
        .await?;
    if preconnect {
        let consent = link.read().await?;
        if consent["kind"] != "granted" || consent["protocol"] != 1 {
            return Err(invalid("Missing shared player grant."));
        }
        if conn.client.provider() == jeeves_models::Provider::Gpt {
            warm_connection(&mut conn.client, conn.login.as_ref(), &mut conn.responses).await?;
        }
    }
    let mut expected = 1;
    loop {
        let mut call = link.read().await?;
        if call["kind"] == "start" && call["id"] == expected {
            let parts = call["parts"]
                .as_u64()
                .filter(|n| (2..=12).contains(n))
                .ok_or_else(|| invalid("Invalid part count"))?;
            let mut body = String::new();
            for i in 0..parts {
                let chunk = link.read().await?;
                if chunk["id"] != expected || chunk["kind"] != "chunk" || chunk["index"] != i {
                    return Err(invalid("Missing message chunk"));
                }
                body.push_str(
                    chunk["part"]
                        .as_str()
                        .ok_or_else(|| invalid("Invalid message chunk"))?,
                );
            }
            call = serde_json::from_str(&body)?;
        }
        if call["kind"] == "end" {
            return Ok(());
        }
        if call["kind"] != "generate" || call["id"] != expected {
            return Err(invalid("Out-of-order model request"));
        }
        let id = expected;
        expected += 1;
        let effort = match call["effort"].as_str() {
            Some("none") => Reasoning::Custom("none".into()),
            Some("low") => Reasoning::Low,
            _ => return Err(invalid("Unknown model effort")),
        };
        let (system, history) = translate(
            call["messages"]
                .as_array()
                .ok_or_else(|| invalid("Missing messages"))?,
        )?;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut client = conn
            .client
            .clone()
            .with_reasoning(effort)
            .with_instructions(system);
        // Chat retries can repeat an already streamed delta; only the
        // Responses lane can safely deliver partial text to the peer.
        if conn.client.provider() == jeeves_models::Provider::Gpt {
            client = client.with_delta_observer(move |delta| {
                if let jeeves_models::Delta::Text(text) = delta {
                    let _ = tx.send(text);
                }
            });
        }
        let Some((head, tail)) = history.split_first() else {
            return Err(invalid("Missing user message"));
        };
        let (prompt, images, history) = if head.reply.state["role"] == "user" {
            (
                head.reply.state["content"].as_str().unwrap_or_default(),
                serde_json::from_value::<Vec<String>>(head.reply.state["images"].clone())?,
                tail,
            )
        } else {
            ("", vec![], history.as_slice())
        };
        let request = Request {
            prompt,
            history,
            images: &images,
            action: None,
        };
        let admit = |n| limit.admit(n);
        let start = std::time::Instant::now();
        let mut first = None;
        let completed = {
            let reply = async {
                if conn.client.provider() == jeeves_models::Provider::Gpt {
                    conn.responses
                        .complete_if(&mut client, request, &admit)
                        .await
                } else {
                    client.complete_if(request, |n| limit.admit(n)).await
                }
            };
            tokio::pin!(reply);
            loop {
                tokio::select! {
                    biased;
                    end=link.read()=>{
                        if end?["kind"]=="end"{return Ok(())}
                        return Err(invalid("An overlapping decision would race the previous move"))
                    }
                    Some(text)=rx.recv()=>{
                        first.get_or_insert(start.elapsed().as_millis());
                        link.send(json!({"kind":"delta","id":id,"text":text})).await?;
                    }
                    result=&mut reply=>break result
                }
            }
        };
        let ms = start.elapsed().as_millis();
        let result = match completed {
            Ok(r) => {
                let u = r.usage;
                let gpt = conn.client.provider() == jeeves_models::Provider::Gpt;
                let stats = json!({"via":if gpt && conn.responses.connected(){"WebSocket"}else{"HTTP/SSE"},"id":id,"first":first,"wire_first":if gpt {conn.responses.first_delta().map(|d|d.as_millis())}else{None},"ms":ms,"input":u.input,"output":u.output,"cached":u.cached,"reasoning":u.reasoning,"effort":call["effort"]});
                println!("PEER {stats}");
                json!({"kind":"result","id":id,"text":r.text,"stats":stats})
            }
            Err(e) => {
                println!("PEER_FAILURE {id} {e:?}");
                json!({"kind":"failed","id":id})
            }
        };
        link.send(result).await?;
    }
}

#[tokio::test]
#[ignore = "opt in only, requires an explicit model and wire ledger for the public Arena"]
async fn matched_arena() {
    let path = Path::new(&std::env::var_os("JEEVES_DESKTOP_CASE").unwrap())
        .canonicalize()
        .unwrap();
    let dir = path.parent().unwrap();
    let _guard = Writer::claim(dir.join("trial.lock"), "public trial").unwrap();
    let spec: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let model = spec["model"].as_str().unwrap();
    assert!(matches!(
        model,
        "gpt-6-luna" | "gpt-5.6-luna" | "gpt-6.1-terra" | "deepseek-flash"
    ));
    let limit = Arc::new(Allowance::for_model(model, 1500));
    assert_eq!(
        limit.left.lock().unwrap().to_owned(),
        spec["limit"].as_u64().unwrap()
    );
    assert!(matches!(
        spec["arm"].as_str(),
        Some("mini" | "jeeves" | "probe")
    ));
    assert!(!dir.join("receipt.json").exists() && !dir.join("trial.json").exists());
    let host = GeneralHost::open(crate::home().unwrap()).unwrap();
    let config = host.config();
    let config = if model == "deepseek-flash" {
        let mut config = config;
        config.provider = ProviderKind::DeepSeek;
        config.model = model.to_owned();
        config.auth.clear();
        config.api_key_env = Some(ProviderKind::DeepSeek.default_key_env().to_owned());
        config.api_base = None;
        config.context_window = None;
        config.reasoning = "medium".into();
        config
    } else {
        let mut config = desktop_config(config.clone(), &config.model).unwrap();
        config.model = model.to_owned();
        config
    };
    let mut conn = host.desktop_transport(config).await.unwrap();
    assert_eq!(conn.client.model_id(), model);
    let wire = limit.clone();
    conn.responses.allow_upgrade(move || wire.admit(0));
    let python = Path::new(spec["python"].as_str().unwrap());
    let runner = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("evals/desktop/match.py");
    let script = format!(
        "exec {} -B {} {} 2>{}",
        quoted(python),
        quoted(&runner),
        quoted(&path),
        quoted(&dir.join("adapter.log"))
    );
    let link = panel(dir, &script);
    let result = tokio::time::timeout(Duration::from_secs(1100), async {
        if spec["arm"] == "jeeves" {
            serve_with(
                link,
                conn,
                Store::open(dir.join("receipt.json")).unwrap(),
                &|n| limit.admit(n),
                |_| keys::Isolated,
            )
            .await
        } else {
            relay(link, conn, &limit, spec["preconnect"] == true).await
        }
    })
    .await
    .unwrap();
    if let Err(e) = result {
        assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);
    }
    assert!(dir.join("trial.json").is_file(), "Missing trial report");
}

#[test]
fn peer_translation_preserves_both_sides_and_rejects_external_images() {
    let mut messages = json!([{"role":"system","content":"agent"},{"role":"user","content":[{"type":"image_url","image_url":{"url":"data:image/jpeg;base64,YQ=="}}]},{"role":"assistant","content":"wait"}]);
    let (system, h) = translate(messages.as_array().unwrap()).unwrap();
    assert_eq!(system, "agent\n");
    assert_eq!(h[0].reply.state["images"][0], "data:image/jpeg;base64,YQ==");
    assert_eq!(h[1].reply.state[0]["content"][0]["text"], "wait");
    messages[1]["content"][0]["image_url"]["url"] = "https://example.invalid".into();
    assert!(translate(messages.as_array().unwrap()).is_err());
}
