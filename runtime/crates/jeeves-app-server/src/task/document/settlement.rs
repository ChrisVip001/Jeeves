use super::*;
use jeeves_engine::workflow::Receipt;
use jeeves_state::verification::Verifications;
use jeeves_state::{TaskStatus, Tasks};
use jeeves_verification::verify::{Acceptance, Verifier};

pub(super) fn check_proposal(task: &TaskRow, run: &Run) -> Result<()> {
    let op = run.prepared()?;
    for check in jeeves_verification::verify::parse_checked(&task.acceptance_json)
        .map_err(anyhow::Error::msg)?
    {
        match check {
            Acceptance::FileExists { path } if path == op.destination => {}
            Acceptance::FileContains { path, pattern, min }
                if path == op.destination && op.body.matches(&pattern).count() >= min => {}
            _ => anyhow::bail!("Document proposal does not satisfy the requested file checks"),
        }
    }
    Ok(())
}

pub(super) async fn finish(
    server: &Server,
    task: &TaskRow,
    run: &Run,
    inbox: &LocalInbox,
    receipt: &Receipt,
) -> Result<()> {
    let op = run.prepared()?;
    let body = inbox.read_delivered(op, receipt).await?;
    let path = super::super::files::materialize(
        &server.settings().home,
        task,
        &op.destination,
        &body,
        &op.id,
    )?;
    let verifier = Verifier {
        run_id: run.execution_id.clone(),
        task_id: task.id.clone(),
        root: task.cwd.as_ref().map(Into::into),
        steps: server.steps.clone(),
        receipts: jeeves_state::Receipts::new(server.pool.clone()),
        commands: None,
    };
    let checks = verifier
        .run(
            &jeeves_verification::verify::parse_checked(&task.acceptance_json)
                .map_err(anyhow::Error::msg)?,
        )
        .await;
    ensure!(
        jeeves_verification::verify::all_passed(&checks),
        "Received document did not meet acceptance"
    );
    let views: Vec<_> = checks.iter().map(|c| c.view()).collect();
    let files: Vec<_> = checks.into_iter().filter_map(|c| c.artifact).collect();
    ensure!(
        !files.is_empty()
            && files
                .iter()
                .all(|f| f.sha256 == jeeves_state::ledger::digest_of(body.as_bytes())),
        "Workspace changed during verification"
    );
    Verifications::new(server.pool.clone())
        .record(
            &task.id,
            &run.execution_id,
            &receipt.id,
            &task.acceptance_json,
            &serde_json::to_string(&views)?,
            &files,
        )
        .await?;
    server
        .artifacts
        .add_with_text(
            &task.id,
            Some(&run.execution_id),
            path.to_str().context("invalid workspace path")?,
            body.len() as i64,
            Some(&body),
        )
        .await?;
    close(
        server,
        task,
        run,
        TaskStatus::Done,
        &format!("{} · 收件回执 {}", op.destination, receipt.id),
    )
    .await
}

pub(super) async fn deny(server: &Server, task: &TaskRow, run: &Run) -> Result<()> {
    close(
        server,
        task,
        run,
        TaskStatus::Cancelled,
        "Document delivery denied by owner",
    )
    .await
}

pub(super) async fn close(
    server: &Server,
    task: &TaskRow,
    run: &Run,
    status: TaskStatus,
    summary: &str,
) -> Result<()> {
    let mut tx = server.pool.begin().await?;
    ensure!(
        sqlx::query(
            "UPDATE workbench_documents SET closed=1 WHERE task_id=? AND revision=? AND closed=0"
        )
        .bind(&task.id)
        .bind(run.revision)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1,
        "Document already closed"
    );
    sqlx::query("UPDATE task_runs SET rounds=? WHERE id=?")
        .bind(run.attempts.len() as i64)
        .bind(&run.execution_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE agent_tasks SET rounds_used=? WHERE id=?")
        .bind(run.attempts.len() as i64)
        .bind(&task.id)
        .execute(&mut *tx)
        .await?;
    Tasks::finish_run_on(
        &mut tx,
        &task.id,
        status,
        Some(summary),
        Some(&run.execution_id),
        Some(summary),
    )
    .await?;
    sqlx::query("DELETE FROM task_pause_fences WHERE task_id=?")
        .bind(&task.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
