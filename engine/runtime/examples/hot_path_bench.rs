//! Hot-path cost of one long task, measured on the real implementations.
//!
//! Run with `cargo run --release -p jeeves-runtime --example hot_path_bench`.
//! Each history round is one assistant tool call plus an ~8 KB mixed-language tool result,
//! the shape a research or coding task accumulates.

use std::time::{Duration, Instant};

use jeeves_provider::{ContentBlock, Message, Role, ToolSchema, Usage};

const RESULT_BYTES: usize = 8 * 1024;
const TOOLS: usize = 30;

fn tool_result_text(round: usize) -> String {
    let unit = format!(
        "round {round}: fn handle(request: &Request) -> Result<Response> {{ parse, validate, dispatch }} 检索结果：项目配置与依赖说明。 "
    );
    let mut text = unit.repeat(RESULT_BYTES / unit.len() + 1);
    let mut end = RESULT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

fn history(rounds: usize) -> Vec<Message> {
    let mut messages = vec![Message::user_text(
        "Survey the repository and write a report.",
    )];
    for round in 0..rounds {
        let id = format!("toolu_{round}");
        messages.push(Message {
            role: Role::Assistant,
            content: vec![
                ContentBlock::Text {
                    text: format!("Reading the next file for round {round}."),
                },
                ContentBlock::ToolUse {
                    id: id.clone(),
                    name: "read_file".into(),
                    input: serde_json::json!({"path": format!("src/module_{round}.rs"), "offset": 0, "limit": 400}),
                    extra: None,
                },
            ],
        });
        messages.push(Message {
            role: Role::User,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: id,
                content: tool_result_text(round),
            }],
        });
    }
    messages
}

fn schemas() -> Vec<ToolSchema> {
    (0..TOOLS)
        .map(|i| ToolSchema {
            name: format!("tool_{i}"),
            description: "Read, search or modify files inside the task workspace. Returns text output or a structured error the model can act on.".into(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Workspace-relative path"},
                    "pattern": {"type": "string", "description": "Search pattern"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 2000}
                },
                "required": ["path"]
            }),
        })
        .collect()
}

fn median<F: FnMut()>(samples: usize, mut work: F) -> Duration {
    let mut times: Vec<Duration> = (0..samples)
        .map(|_| {
            let start = Instant::now();
            work();
            start.elapsed()
        })
        .collect();
    times.sort();
    times[samples / 2]
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// The CPU work `run_inner` repeats each iteration before the model call:
/// two history clones, a full-history token estimate and a tool-schema estimate. The last
/// column is the same estimate through `TokenCache` with one new round since the last call.
fn loop_iteration(rounds: usize) -> (f64, f64, f64, f64, f64) {
    let messages = history(rounds);
    let tools = schemas();
    let clones = median(15, || {
        let request = messages.clone();
        let model = request.clone();
        std::hint::black_box(model);
    });
    let estimate = median(7, || {
        std::hint::black_box(jeeves_provider::tokens::estimate_messages(&messages));
    });
    let tool_estimate = median(15, || {
        std::hint::black_box(jeeves_provider::tokens::estimate_tools(&tools));
    });
    let tail = median(15, || {
        std::hint::black_box(jeeves_provider::tokens::estimate_messages(
            &messages[messages.len() - 2..],
        ));
    });
    let mut cache = jeeves_provider::tokens::TokenCache::default();
    cache.messages(&messages[..messages.len() - 2]);
    cache.tools(&tools);
    let cached = median(15, || {
        std::hint::black_box(cache.messages(&messages) + cache.tools(&tools));
    });
    (
        ms(clones),
        ms(estimate),
        ms(tool_estimate),
        ms(tail),
        ms(cached),
    )
}

async fn checkpoint_write(pool: &sqlx::SqlitePool, rounds: usize, turn: &str) -> (f64, f64, usize) {
    let checkpoints = jeeves_state::Checkpoints::new(pool.clone());
    let messages = history(rounds);
    let bytes = serde_json::to_string(&messages).expect("serialize").len();
    let serialize = median(15, || {
        let json = serde_json::to_string(&messages).expect("serialize");
        std::hint::black_box(jeeves_state::ledger::digest_of(json.as_bytes()));
    });
    let mut times = Vec::new();
    for iteration in 0..9 {
        let cp = jeeves_loop::Checkpoint {
            operations: Vec::new(),
            round_id: "round-bench".into(),
            messages: messages.clone(),
            iterations: iteration,
            usage: Usage::default(),
        };
        let start = Instant::now();
        jeeves_runtime::checkpoint::record(
            &checkpoints,
            turn,
            "session-bench",
            "Survey",
            None,
            1,
            cp,
        )
        .await
        .expect("checkpoint");
        times.push(start.elapsed());
    }
    times.sort();
    (ms(serialize), ms(times[times.len() / 2]), bytes)
}

fn write_skills(dir: &std::path::Path, count: usize) {
    for i in 0..count {
        let folder = dir.join(format!("skill-{i}"));
        std::fs::create_dir_all(&folder).expect("skill dir");
        let body = "Step one. Step two. Check the output before replying.\n".repeat(40);
        std::fs::write(
            folder.join("SKILL.md"),
            format!("---\nname: skill-{i}\ndescription: Handles workflow number {i} for the user\n---\n{body}"),
        )
        .expect("skill file");
    }
}

fn skills_per_turn(dir: &std::path::Path) -> (f64, f64) {
    let fresh = median(25, || {
        let mut loader = jeeves_memory::skills::SkillLoader::new(vec![dir.to_path_buf()]);
        std::hint::black_box(loader.hits_capped("please run skill-7 on this", 1_200));
        std::hint::black_box(loader.index_text(200));
    });
    let mut kept = jeeves_memory::skills::SkillLoader::new(vec![dir.to_path_buf()]);
    let reused = median(25, || {
        std::hint::black_box(kept.hits_capped("please run skill-7 on this", 1_200));
        std::hint::black_box(kept.index_text(200));
    });
    (ms(fresh), ms(reused))
}

fn notification_encoding(count: usize) -> (f64, f64) {
    let frames: Vec<jeeves_protocol::ServerNotification> = (0..count)
        .map(|i| {
            jeeves_protocol::ServerNotification::TextDelta(jeeves_protocol::TextDeltaNotification {
                turn_id: "turn-bench-0001".into(),
                delta: format!("token {i} 的增量文本 "),
            })
        })
        .collect();
    let current = median(9, || {
        for frame in &frames {
            let envelope = jeeves_protocol::JsonRpcNotification {
                jsonrpc: jeeves_protocol::JSONRPC_VERSION.to_string(),
                method: "turn/notification".to_string(),
                params: Some(serde_json::to_value(frame).expect("serialize")),
            };
            std::hint::black_box(serde_json::to_string(&envelope).expect("serialize"));
        }
    });
    #[derive(serde::Serialize)]
    struct Borrowed<'a> {
        jsonrpc: &'static str,
        method: &'static str,
        params: &'a jeeves_protocol::ServerNotification,
    }
    let direct = median(9, || {
        for frame in &frames {
            let envelope = Borrowed {
                jsonrpc: jeeves_protocol::JSONRPC_VERSION,
                method: "turn/notification",
                params: frame,
            };
            std::hint::black_box(serde_json::to_string(&envelope).expect("serialize"));
        }
    });
    (ms(current), ms(direct))
}

#[tokio::main]
async fn main() {
    let scratch = tempfile::tempdir().expect("scratch dir");
    let pool = jeeves_state::open(&scratch.path().join("state.db"))
        .await
        .expect("state.db");

    println!("== Per-iteration CPU before each model call (median ms)");
    println!(
        "{:>6} {:>10} {:>12} {:>12} {:>12} {:>12} {:>14}",
        "rounds",
        "history",
        "2x clone",
        "full estimate",
        "tool estimate",
        "tail estimate",
        "cached estimate"
    );
    let mut per_round = Vec::new();
    for rounds in [10, 25, 50, 100] {
        let (clones, estimate, tools, tail, cached) = loop_iteration(rounds);
        let bytes = serde_json::to_string(&history(rounds))
            .expect("serialize")
            .len();
        println!(
            "{rounds:>6} {:>8}KB {clones:>12.3} {estimate:>12.3} {tools:>12.3} {tail:>12.3} {cached:>14.3}",
            bytes / 1024
        );
        per_round.push((rounds, clones + estimate + tools, tail));
    }

    println!("\n== Checkpoint write: full-history serialize + digest + SQLite upsert (median ms)");
    println!(
        "{:>6} {:>10} {:>12} {:>12}",
        "rounds", "json", "serialize", "record()"
    );
    let mut checkpoint_ms = Vec::new();
    for rounds in [10, 25, 50, 100] {
        let (serialize, write, bytes) =
            checkpoint_write(&pool, rounds, &format!("turn-{rounds}")).await;
        println!(
            "{rounds:>6} {:>8}KB {serialize:>12.3} {write:>12.3}",
            bytes / 1024
        );
        checkpoint_ms.push((rounds, write));
    }

    println!("\n== Cumulative over one task of N rounds (sum over every iteration, ms)");
    println!(
        "{:>6} {:>16} {:>18} {:>20}",
        "rounds", "loop CPU now", "loop CPU tail-only", "checkpoints (1/round)"
    );
    for &(rounds, _, _) in &per_round {
        let mut now = 0.0;
        let mut incremental = 0.0;
        let mut written = 0.0;
        for step in 1..=rounds {
            let (_, cost, tail) = interpolate(&per_round, step);
            now += cost;
            incremental += tail;
            written += interpolate_cp(&checkpoint_ms, step);
        }
        println!("{rounds:>6} {now:>16.1} {incremental:>18.1} {written:>20.1}");
    }

    let skills = scratch.path().join("skills");
    write_skills(&skills, 30);
    let (fresh, reused) = skills_per_turn(&skills);
    println!("\n== Skills, 30 SKILL.md files (median ms per turn)");
    println!("new loader every turn (current): {fresh:.3}");
    println!("loader kept across turns:        {reused:.3}");

    let (current, direct) = notification_encoding(10_000);
    println!("\n== 10,000 textDelta frames (median ms)");
    println!("to_value + to_string (current): {current:.3}");
    println!("borrowed envelope, one pass:    {direct:.3}");
}

fn interpolate(points: &[(usize, f64, f64)], rounds: usize) -> (usize, f64, f64) {
    let scale = |a: f64, b: f64, lo: usize, hi: usize| {
        a + (b - a) * (rounds.saturating_sub(lo)) as f64 / (hi - lo) as f64
    };
    let window = points
        .windows(2)
        .find(|w| rounds <= w[1].0)
        .unwrap_or(&points[points.len() - 2..]);
    let (lo, hi) = (window[0], window[1]);
    if rounds <= lo.0 {
        return (rounds, lo.1 * rounds as f64 / lo.0 as f64, lo.2);
    }
    (
        rounds,
        scale(lo.1, hi.1, lo.0, hi.0),
        scale(lo.2, hi.2, lo.0, hi.0),
    )
}

fn interpolate_cp(points: &[(usize, f64)], rounds: usize) -> f64 {
    let triples: Vec<(usize, f64, f64)> = points.iter().map(|&(r, v)| (r, v, 0.0)).collect();
    interpolate(&triples, rounds).1
}
