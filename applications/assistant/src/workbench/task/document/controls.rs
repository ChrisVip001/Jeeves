//! Owner actions under the same task-control lock as dispatch and settlement.
use super::*;
use jeeves_state::TaskStatus;

pub(in crate::workbench::task) async fn resume(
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
    ensure!(
        jeeves_state::workbench::resume_checkpoint(
            &mut tx,
            &task.id,
            &serde_json::to_string(&run)?,
            run.revision,
            revision,
        )
        .await?,
        "Document changed before resume"
    );
    jeeves_state::workbench::resume_task(&mut tx, &task.id, &run.execution_id).await?;
    ensure!(
        jeeves_state::workbench::resume_run(&mut tx, &task.id, &run.execution_id).await?,
        "Document run no longer owns this task"
    );
    jeeves_state::workbench::clear_pause_fences(&mut tx, &task.id).await?;
    tx.commit().await?;
    changed(server, sink, &task.id).await?;
    kick(server, sink, &task.id);
    Ok(())
}

pub(in crate::workbench::task) async fn cancel(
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

pub(in crate::workbench::task) async fn activate_goal(
    server: &Server,
    task: &TaskRow,
) -> Result<bool> {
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
        ensure!(
            jeeves_state::workbench::stale_grant(
                &mut tx,
                &task.id,
                &serde_json::to_string(&run)?,
                run.revision,
                previous,
            )
            .await?,
            "Stale document grant"
        );
    }
    tx.commit().await?;
    Ok(changed)
}
