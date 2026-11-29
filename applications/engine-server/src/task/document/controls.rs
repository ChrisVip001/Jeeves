//! Owner actions under the same task-control lock as dispatch and settlement.
use super::*;
use jeeves_state::TaskStatus;

pub(in crate::task) async fn resume(
    server: &Server,
    sink: &EventSink,
    task: &TaskRow,
) -> Result<()> {
    if task.status == TaskStatus::Running {
        return Ok(());
    }
    ensure!(
        matches!(
            task.status,
            TaskStatus::Suspended | TaskStatus::NeedsAttention
        ),
        "Document cannot resume in this state"
    );
    let worker = server.session_write_lock(&format!("document-worker:{}", task.id));
    let _idle = worker
        .try_lock()
        .context("Previous document execution is still stopping; resume after it stops")?;
    let mut run = load(&server.engine.pool, &task.id).await?;
    let revision = run.revision;
    let invalid =
        run.phase == Phase::AwaitingApproval && settlement::check_proposal(task, &run).is_err();
    run.resume_document(invalid)?;
    let mut tx = server.engine.pool.begin().await?;
    ensure!(sqlx::query("UPDATE workbench_documents SET checkpoint=?,revision=?,grant_policy=NULL,offered_at=unixepoch()
                    WHERE task_id=? AND revision=? AND closed=0")
        .bind(serde_json::to_string(&run)?).bind(run.revision).bind(&task.id).bind(revision)
        .execute(&mut *tx).await?.rows_affected()==1,"Document changed before resume");
    sqlx::query("UPDATE agent_tasks SET status='running',current_turn_id=?,last_stop_reason=NULL,suspend_reason=NULL,updated_at=datetime('now') WHERE id=?")
        .bind(&run.execution_id).bind(&task.id).execute(&mut *tx).await?;
    ensure!(sqlx::query("UPDATE task_runs SET status='running',stop_reason=NULL WHERE id=(SELECT id FROM active_document_runs WHERE task_id=?) AND id=?")
        .bind(&task.id).bind(&run.execution_id).execute(&mut *tx).await?.rows_affected()==1, "Document run no longer owns this task");
    sqlx::query("DELETE FROM task_pause_fences WHERE task_id=?")
        .bind(&task.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    changed(server, sink, &task.id).await?;
    kick(server, sink, &task.id);
    Ok(())
}

pub(in crate::task) async fn cancel(
    server: &Server,
    sink: &EventSink,
    task: &TaskRow,
) -> Result<()> {
    let run = load(&server.engine.pool, &task.id).await?;
    ensure!(
        !matches!(run.phase, Phase::Dispatched | Phase::Delivered(_)),
        "Receipt reconciliation is pending; resume to settle the delivery"
    );
    server.interrupt_turn(&run.execution_id);
    settlement::close(
        server,
        task,
        &run,
        TaskStatus::Cancelled,
        "Document cancelled by owner",
    )
    .await?;
    changed(server, sink, &task.id).await
}

pub(in crate::task) async fn activate_goal(server: &Server, task: &TaskRow) -> Result<bool> {
    let mut run = load(&server.engine.pool, &task.id).await?;
    ensure!(
        !matches!(
            run.phase,
            Phase::Dispatched | Phase::Delivered(_) | Phase::Denied
        ),
        "Delivery is already in progress or closed; use a follow-up for a new goal"
    );
    let mut tx = server.engine.pool.begin().await?;
    let changed = jeeves_state::Tasks::answer_goal_on(&mut tx, &task.id, true).await?;
    if changed && run.phase == Phase::Approved {
        let previous = run.revision;
        run.resume_document(false)?;
        ensure!(sqlx::query("UPDATE workbench_documents SET revision=?, checkpoint=?, grant_policy=NULL, offered_at=unixepoch()
            WHERE task_id=? AND revision=? AND closed=0")
            .bind(run.revision).bind(serde_json::to_string(&run)?).bind(&task.id).bind(previous)
            .execute(&mut *tx).await?.rows_affected()==1, "Stale document grant");
    }
    tx.commit().await?;
    Ok(changed)
}
