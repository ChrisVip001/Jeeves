//! Bind immutable admission arguments and subsequent executions to the local task.
use super::Binding;
use anyhow::{Context, Result, ensure};
use jeeves_state::{
    NewTask, TaskStatus, Tasks,
    admission::TaskRunAdmission,
    external_waits::{ExternalWaits, NewInputCondition},
};
use serde::Deserialize;
use sqlx::{SqliteConnection, SqlitePool};

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Input {
    source: String,
    event_key: String,
    description: String,
    expires_at: Option<String>,
}

pub(super) struct Assignment<'a> {
    pub pack: Option<(&'a std::path::Path, &'a str)>,
    pub registry: Option<&'a jeeves_tools::ToolRegistry>,
    pub evidence_reads: Option<jeeves_react_runtime::evidence_scope::EvidenceReads>,
    pub goal: &'a str,
    pub acceptance: &'a str,
    pub condition: Option<&'a str>,
    pub input: Option<Input>,
    pub max_rounds: i32,
}
pub(super) async fn start(
    pool: &SqlitePool,
    id: &str,
    binding: &Binding,
    assignment: Assignment<'_>,
) -> Result<()> {
    let Assignment {
        goal,
        pack,
        registry,
        evidence_reads,
        acceptance,
        condition,
        input,
        max_rounds,
    } = assignment;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let binding = serde_json::to_string(binding)?;
    let saved:Option<(String,String,String,Option<String>)>=sqlx::query_as(
        "SELECT c.user_message,r.binding,t.acceptance_json,t.goal_condition FROM turn_checkpoints c JOIN agent_tasks t ON t.id=c.run_id JOIN run_model_routes r ON r.run_id=c.run_id WHERE c.turn_id=?"
    ).bind(id).fetch_optional(&mut *tx).await?;
    if let Some((original, route, checks, goal_condition)) = saved {
        let prior:Option<(String,String,String,Option<String>)>=sqlx::query_as("SELECT source,event_key,description,expires_at FROM task_input_conditions WHERE task_id=?")
            .bind(id).fetch_optional(&mut *tx).await?;
        let prior = prior.map(|(source, event_key, description, expires_at)| Input {
            source,
            event_key,
            description,
            expires_at,
        });
        let (stored, proof): (Option<String>, Option<String>) =
            sqlx::query_as("SELECT evidence_reads,evidence_bindings FROM agent_tasks WHERE id=?")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;
        ensure!(
            stored
                == evidence_reads
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?
                && jeeves_react_runtime::evidence_scope::saved_pack(proof.as_deref())?.as_deref()
                    == pack.map(|(_, id)| id)
                && original == goal
                && route == binding
                && checks == acceptance
                && goal_condition.as_deref() == condition
                && prior == input,
            "This run ID already has another assignment, route or acceptance contract"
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
            goal_condition: condition,
            goal_draft: None,
            acceptance_json: acceptance,
            budget_json: "{}",
            cwd: None,
            max_rounds,
            tier: None,
        },
        None,
    )
    .await?;
    if let Some(reads) = evidence_reads {
        jeeves_react_runtime::evidence_scope::save(
            &mut tx,
            id,
            &reads,
            acceptance,
            pack,
            registry.context("Missing evidence registry")?,
        )
        .await?;
    }
    if let Some(input) = input {
        ExternalWaits::define_on(
            &mut tx,
            NewInputCondition {
                condition_id: &format!("{id}:input"),
                task_id: id,
                source: &input.source,
                event_key: &input.event_key,
                description: &input.description,
                expires_at: input.expires_at.as_deref(),
            },
        )
        .await?;
    }
    admit(&mut tx, id, id, goal, &binding).await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn rerun(pool: &SqlitePool, task: &str, key: &str) -> Result<()> {
    ensure!(
        !key.trim().is_empty() && key.len() <= 256,
        "Invalid rerun request key"
    );
    let run = format!(
        "general-run:{}",
        jeeves_engine::workflow::digest(&["rerun", task, key])
    );
    ensure!(run != task, "Run identity collision");
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing: Option<String> = sqlx::query_scalar("SELECT task_id FROM task_runs WHERE id=?")
        .bind(&run)
        .fetch_optional(&mut *tx)
        .await?;
    if let Some(owner) = existing {
        ensure!(owner == task, "Run identity belongs to another task");
        return Ok(());
    }
    let (goal,binding):(String,String)=sqlx::query_as("SELECT c.user_message,r.binding FROM turn_checkpoints c JOIN run_model_routes r ON r.run_id=c.run_id WHERE c.turn_id=? AND c.session_id=?")
        .bind(task).bind(task).fetch_optional(&mut *tx).await?.context("Missing original assignment")?;
    let changed=sqlx::query("UPDATE agent_tasks SET status='pending',current_turn_id=NULL,finished_at=NULL,last_stop_reason=NULL,checks_json='[]',rounds_used=0 WHERE id=? AND status='done' AND NOT EXISTS(SELECT 1 FROM task_pause_fences WHERE task_id=?)")
        .bind(task).bind(task).execute(&mut *tx).await?;
    ensure!(
        changed.rows_affected() == 1,
        "Only a completed task can start another run"
    );
    admit(&mut tx, task, &run, &goal, &binding).await?;
    tx.commit().await?;
    Ok(())
}

async fn admit(
    conn: &mut SqliteConnection,
    task: &str,
    run: &str,
    goal: &str,
    binding: &str,
) -> Result<()> {
    jeeves_react_runtime::lifecycle::admit_on(
        conn,
        TaskRunAdmission {
            task_id: task,
            session_id: task,
            run_id: run,
            turn_id: run,
            expected_status: TaskStatus::Pending,
            lease_owner: None,
            notify_requested: false,
            notify_target: None,
        },
        goal,
        binding,
    )
    .await?;
    sqlx::query("INSERT INTO run_model_routes(run_id,binding) VALUES(?,?)")
        .bind(run)
        .bind(binding)
        .execute(conn)
        .await?;
    Ok(())
}
