use crate::{EventSink, Server};
use jeeves_state::{CheckpointRow, TaskRow};

/// Called while holding the task-control lock, after acquiring the execution slot.
pub(super) async fn can_resume(
    server: &Server,
    sink: &EventSink,
    row: &CheckpointRow,
    task: &TaskRow,
    expected: &str,
) -> bool {
    let turn_id = &row.turn_id;
    match jeeves_state::human_pauses::HumanPauses::new(server.pool.clone())
        .is_paused(&task.id)
        .await
    {
        Ok(false) => (),
        Ok(true) => {
            let _ = server.checkpoints.finish(turn_id, "suspended").await;
            eprintln!(
                "(jeeves) task {} remains paused by the user; automatic recovery was refused",
                task.id
            );
            crate::task::notify(
                sink,
                task,
                Some("Paused by the user; explicit continuation is required"),
            );
            return false;
        }
        Err(error) => {
            eprintln!("(jeeves) human pause could not be verified; recovery stopped: {error}");
            return false;
        }
    }
    match crate::browser::is_held(&server.pool, &task.id).await {
        Ok(false) => (),
        Ok(true) => {
            let _ = server.checkpoints.finish(turn_id, "suspended").await;
            eprintln!(
                "(jeeves) task {} is held: the human was in control of its browser when the Runtime stopped; automatic recovery was refused",
                task.id
            );
            crate::task::notify(
                sink,
                task,
                Some(
                    "Held while you were in control of the browser; open a fresh browser to continue",
                ),
            );
            return false;
        }
        Err(error) => {
            eprintln!("(jeeves) browser hold could not be verified; recovery stopped: {error}");
            return false;
        }
    }
    match server.runs.list_by_task(&task.id, 1).await {
        Ok(runs) if runs.first().map(|run| run.id.as_str()) == row.run_id.as_deref() => (),
        Ok(_) => {
            if let Err(error) = server.checkpoints.finish(turn_id, "abandoned").await {
                eprintln!("(jeeves) stale checkpoint could not be closed: {error}");
            }
            if let Some(id) = &row.run_id
                && let Err(error) = server.runs.supersede(id).await
            {
                eprintln!("(jeeves) stale run could not be suspended: {error}");
            }
            eprintln!(
                "(jeeves) checkpoint {turn_id} belongs to an older execution; it will not resume"
            );
            return false;
        }
        Err(error) => {
            eprintln!("(jeeves) latest execution could not be verified; recovery stopped: {error}");
            return false;
        }
    }
    match server.tasks.get(&task.id).await {
        Ok(Some(current)) if current.status.is_open() => {}
        _ => {
            eprintln!("(jeeves) recovered task is no longer open; execution stopped");
            return false;
        }
    }

    match server.checkpoints.get(turn_id).await {
        Ok(Some(current))
            if current.status == expected
                && current.run_id == row.run_id
                && current.start_input_json == row.start_input_json
                && current.round_id == row.round_id
                && current.iterations == row.iterations
                && (row.start_input_json.is_none()
                    || current.messages_json == row.messages_json) => {}
        _ => {
            eprintln!("(jeeves) recovered checkpoint admission changed; execution stopped");
            return false;
        }
    }
    true
}
