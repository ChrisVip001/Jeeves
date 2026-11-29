//! A local OS owner drives general tool work and reconciles uncertain calls in a separate task store.
mod admission;
mod approval;
mod execution;

use anyhow::{Context, Result, bail, ensure};
use jeeves_mcp::config::Config;
use jeeves_react_runtime::model::LocalProfile;
use jeeves_react_runtime::{input, lifecycle, waits};
use jeeves_state::{Tasks, operations::ToolOperations};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::Path;

const USAGE: &str = "general start ID PROFILE GOAL [--acceptance JSON] [--goal-condition TEXT] [--wait-input JSON] [--evidence-reads JSON] [--capability-pack ID] | general drive ID | general revise ID RUN MESSAGE_ID INSTRUCTION | general pause ID | general resume ID | general signal ID SOURCE KEY EVENT JSON | general rerun ID REQUEST_KEY | general status ID | general reconcile ID OPERATION CHECKPOINT_DIGEST RESOLUTION EVIDENCE";

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Binding {
    version: i32,
    profile: String,
    route: String,
    tools: String,
}

struct Model {
    binding: Binding,
    local: LocalProfile,
    config: Config,
}

impl Model {
    fn open(home: &Path, profile_id: &str) -> Result<Self> {
        let local = LocalProfile::open(home, profile_id, "general-react-v1")?;
        let mut config = match std::fs::read_to_string(home.join("mcp.json")) {
            Ok(text) => Config::parse(&text).map_err(anyhow::Error::msg)?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Config::default(),
            Err(err) => return Err(err.into()),
        };
        for server in &mut config.servers {
            server.manifest = server
                .effective_manifest(home)
                .map_err(anyhow::Error::msg)?
                .map(jeeves_mcp::manifest::ManifestSource::Inline);
            server.tool_switches.clear();
        }
        let tools = jeeves_state::ledger::digest_of(&serde_json::to_vec(&config)?);
        let route = local.route.clone();
        Ok(Self {
            local,
            config,
            binding: Binding {
                version: 1,
                profile: profile_id.into(),
                route,
                tools,
            },
        })
    }
}

pub(super) async fn command(home: &Path, args: &[String]) -> Result<()> {
    let [cmd, id, rest @ ..] = args else {
        bail!("{USAGE}")
    };
    ensure!(
        !id.trim().is_empty() && id.len() <= 256,
        "Task ID must have 1 to 256 bytes"
    );
    let dir = home.join("engine/general");
    super::prepare_directory(&dir)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(jeeves_engine::workflow::digest(&["run", id])))?;
    let mut owns_run = match lock.try_lock() {
        Ok(()) => true,
        Err(std::fs::TryLockError::WouldBlock)
            if matches!(cmd.as_str(), "status" | "pause" | "signal" | "revise") =>
        {
            false
        }
        Err(error) => {
            return Err(anyhow::Error::new(error).context("Another process owns this run"));
        }
    };
    let pool = jeeves_state::open(&dir.join("state.db")).await?;
    match (cmd.as_str(), rest) {
        ("start", [profile, goal, options @ ..]) => {
            let mut pack = None;
            let mut evidence_reads = None;
            let mut criteria = None;
            let mut condition = None;
            let mut wait_input = None;
            let (flags, rest) = options.as_chunks::<2>();
            ensure!(rest.is_empty(), "{USAGE}");
            for pair in flags {
                match pair[0].as_str() {
                    "--evidence-reads" if evidence_reads.is_none() => {
                        evidence_reads = Some(serde_json::from_str(&pair[1])?)
                    }
                    "--capability-pack" if pack.is_none() => pack = Some(pair[1].as_str()),
                    "--wait-input" if wait_input.is_none() => {
                        wait_input = Some(serde_json::from_str(&pair[1])?)
                    }
                    "--acceptance" if criteria.is_none() => criteria = Some(pair[1].as_str()),
                    "--goal-condition" if condition.is_none() && !pair[1].trim().is_empty() => {
                        condition = Some(pair[1].as_str())
                    }
                    _ => bail!("{USAGE}"),
                }
            }
            let acceptance =
                jeeves_react_runtime::contract::acceptance_json(criteria.unwrap_or("[]"))
                    .map_err(anyhow::Error::msg)?;
            ensure!(!goal.trim().is_empty(), "Empty assignment");
            pack = jeeves_react_runtime::capability_pack::select(
                pack,
                Some(goal),
                evidence_reads.is_some(),
            )?;
            let public = Some(jeeves_react_runtime::public_research::ID);
            let acceptance = if pack == public {
                jeeves_react_runtime::public_research::acceptance(&acceptance)?
            } else {
                acceptance
            };
            let model = Model::open(home, profile)?;
            let registry = if evidence_reads.is_some() || pack == public {
                let client = jeeves_mcp::McpClient::connect_config(home, &model.config).await;
                let registry =
                    execution::tool_registry(&client, &model.local.settings, pack == public, None);
                client.close().await;
                Some(registry)
            } else {
                None
            };
            admission::start(
                &pool,
                id,
                &model.binding,
                admission::Assignment {
                    goal,
                    pack: pack.map(|id| (home, id)),
                    registry: registry.as_ref(),
                    evidence_reads,
                    acceptance: &acceptance,
                    condition,
                    input: wait_input,
                    max_rounds: model.local.settings.goal_max_rounds,
                },
            )
            .await?;
        }
        ("revise", [run, message, instruction]) => {
            let fresh =
                jeeves_react_runtime::revisions::record(&pool, id, run, message, instruction)
                    .await?;
            println!("{}", json!({"runId": run, "recorded": fresh}));
            return Ok(());
        }
        ("drive", []) => execution::drive(home, &pool, id, false).await?,
        ("resume", []) => execution::drive(home, &pool, id, true).await?,
        ("pause", []) => {
            waits::pause(&pool, id, "paused by the user").await?;
            if !owns_run {
                lock.lock()?;
                owns_run = true;
            }
        }
        ("signal", [source, key, event, payload]) => {
            let (_, fresh) = input::signal(
                &pool,
                &format!("{id}:input"),
                source,
                key,
                event,
                &serde_json::from_str(payload)?,
            )
            .await?;
            if !fresh {
                eprintln!("(jeeves) duplicate input event acknowledged for task {id}");
            }
        }
        ("rerun", [key]) => admission::rerun(&pool, id, key).await?,
        ("status", []) => (),
        ("reconcile", [operation, digest, resolution, evidence]) => {
            jeeves_react_runtime::lifecycle::reconcile(
                &pool,
                id,
                operation,
                digest,
                resolution,
                evidence,
                |_| false,
            )
            .await?;
        }
        _ => bail!("{USAGE}"),
    }
    let task = Tasks::new(pool.clone())
        .get(id)
        .await?
        .context("Task not found")?;
    let cp = lifecycle::checkpoint(&pool, &task)
        .await?
        .context("Missing checkpoint")?;
    if owns_run {
        jeeves_react_runtime::lifecycle::restore_intents(&pool, &task, Some(&cp), |_| false)
            .await?;
    }
    let ledger = ToolOperations::new(pool.clone()).list(id).await?;
    let run_receipts:Vec<(String,String)>=sqlx::query_as("SELECT run_id,status FROM task_completions WHERE task_id=? AND run_id IS NOT NULL ORDER BY rowid").bind(id).fetch_all(&pool).await?;
    let receipts: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT status,summary FROM task_completions WHERE task_id=? ORDER BY id")
            .bind(id)
            .fetch_all(&pool)
            .await?;
    println!(
        "{}",
        json!({"task":id,"runId":cp.run_id,"runReceipts":run_receipts,"status":task.status.as_str(),"reason":task.last_stop_reason,"receipts":receipts,
        "checkpointDigest":jeeves_state::ledger::digest_of(cp.messages_json.as_bytes()),"operations":ledger.into_iter()
          .map(|o|json!({"id":o.id,"tool":o.tool,"input":o.input_json,"status":o.status,"output":o.output_preview,"evidence":o.evidence})).collect::<Vec<_>>() })
    );
    Ok(())
}
