use super::*;
use jeeves_engine::workflow::Receipt;
use jeeves_state::verification::Verifications;
use jeeves_state::{TaskStatus, Tasks};
use jeeves_verification::verify::Verifier;

pub(super) fn check_proposal(task: &TaskRow, run: &Run) -> Result<()> {
    let op = run.prepared()?;
    let checks = jeeves_verification::verify::parse_checked(&task.acceptance_json)
        .map_err(anyhow::Error::msg)?;
    jeeves_packs::document::Contract::select(&checks)
        .context("Unsupported document acceptance")?
        .verify(&op.destination, &op.body)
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
    let path = crate::workbench::task::files::materialize(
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
        steps: server.engine.steps.clone(),
        receipts: jeeves_state::Receipts::new(server.engine.pool.clone()),
        commands: None,
        source_check: Some(jeeves_research_pack::research::check),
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
    Verifications::new(server.engine.pool.clone())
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
        .engine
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
    let mut tx = server.engine.pool.begin().await?;
    ensure!(
        jeeves_state::workbench::close_document(&mut tx, &task.id, run.revision).await?,
        "Document already closed"
    );
    jeeves_state::workbench::set_rounds(&mut tx, &run.execution_id, run.attempts.len() as i64)
        .await?;
    jeeves_state::workbench::set_rounds_used(&mut tx, &task.id, run.attempts.len() as i64).await?;
    Tasks::finish_run_on(
        &mut tx,
        &task.id,
        status,
        Some(summary),
        Some(&run.execution_id),
        Some(summary),
    )
    .await?;
    jeeves_state::workbench::clear_pause_fences(&mut tx, &task.id).await?;
    tx.commit().await?;
    Ok(())
}
