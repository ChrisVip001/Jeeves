//! A local OS owner drives general tool work and reconciles uncertain calls in a separate task store.
mod approval;
mod execution;

use anyhow::{Context, Result, bail, ensure};
use jeeves_mcp::config::Config;
use jeeves_react_runtime::model::LocalProfile;
use jeeves_state::{
    Checkpoints, NewTask, TaskStatus, Tasks,
    admission::TaskRunAdmission,
    operations::{OperationOwner, Reconciliation, ToolOperations},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqlitePool;
use std::path::Path;

const USAGE: &str = "general start ID PROFILE GOAL | general drive ID | general status ID | general reconcile ID OPERATION CHECKPOINT_DIGEST RESOLUTION EVIDENCE";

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
    let _owner = if cmd != "status" {
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join(jeeves_engine::workflow::digest(&["run", id])))?;
        lock.try_lock().context("Another process owns this run")?;
        Some(lock)
    } else {
        None
    };
    let pool = jeeves_state::open(&dir.join("state.db")).await?;
    match (cmd.as_str(), rest) {
        ("start", [profile, goal]) => {
            ensure!(!goal.trim().is_empty(), "Empty assignment");
            let model = Model::open(home, profile)?;
            start(&pool, id, goal, &model.binding).await?;
        }
        ("drive", []) => execution::drive(home, &pool, id).await?,
        ("status", []) => (),
        ("reconcile", [operation, digest, resolution, evidence]) => {
            let cp = Checkpoints::new(pool.clone())
                .get(id)
                .await?
                .context("Missing checkpoint")?;
            let ledger = ToolOperations::new(pool.clone());
            let op = ledger
                .get(operation)
                .await?
                .filter(|r| r.run_id.as_deref() == Some(id) && r.task_id.as_deref() == Some(id))
                .context("Operation does not belong to this run")?;
            let messages = jeeves_react_runtime::recovery::reconciled_messages(
                &cp, &op, digest, resolution, evidence,
            )
            .map_err(anyhow::Error::msg)?;
            ledger
                .reconcile(Reconciliation {
                    owner: OperationOwner::Task(id),
                    operation_id: operation,
                    expected_checkpoint_digest: digest,
                    resolution,
                    evidence,
                    messages_json: &messages,
                })
                .await?;
        }
        _ => bail!("{USAGE}"),
    }
    let task = Tasks::new(pool.clone())
        .get(id)
        .await?
        .context("Task not found")?;
    let cp = Checkpoints::new(pool.clone())
        .get(id)
        .await?
        .context("Missing checkpoint")?;
    let ledger = ToolOperations::new(pool.clone()).list(id).await?;
    let receipts: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT status,summary FROM task_completions WHERE task_id=? ORDER BY id")
            .bind(id)
            .fetch_all(&pool)
            .await?;
    println!(
        "{}",
        json!({"task":id,"status":task.status.as_str(),"reason":task.last_stop_reason,"receipts":receipts,
        "checkpointDigest":jeeves_state::ledger::digest_of(cp.messages_json.as_bytes()),"operations":ledger.into_iter()
          .map(|o|json!({"id":o.id,"tool":o.tool,"input":o.input_json,"status":o.status,"output":o.output_preview,"evidence":o.evidence})).collect::<Vec<_>>() })
    );
    Ok(())
}

async fn start(pool: &SqlitePool, id: &str, goal: &str, binding: &Binding) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let saved: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT c.user_message,r.binding FROM turn_checkpoints c JOIN run_model_routes r ON r.run_id=c.run_id WHERE c.turn_id=?",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let input = serde_json::to_string(binding)?;
    if let Some((original, previous)) = saved {
        ensure!(
            original == goal && previous.as_deref() == Some(&input),
            "This run ID already has another assignment or route"
        );
        return Ok(());
    }
    sqlx::query("INSERT INTO sessions(id) VALUES(?)")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO session_permissions(session_id,mode,revision) VALUES(?,'standard',1)")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    Tasks::insert(
        &mut tx,
        NewTask {
            id,
            session_id: Some(id),
            title: goal,
            goal_condition: None,
            goal_draft: None,
            acceptance_json: "[]",
            budget_json: "{}",
            cwd: None,
            max_rounds: 1,
            tier: None,
        },
        None,
    )
    .await?;
    TaskRunAdmission {
        task_id: id,
        session_id: id,
        run_id: id,
        turn_id: id,
        expected_status: TaskStatus::Pending,
        lease_owner: None,
        notify_requested: false,
        notify_target: None,
    }
    .commit_on(&mut tx, goal, &input)
    .await?;
    sqlx::query("INSERT INTO run_model_routes(run_id,binding) VALUES(?,?)")
        .bind(id)
        .bind(input)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
