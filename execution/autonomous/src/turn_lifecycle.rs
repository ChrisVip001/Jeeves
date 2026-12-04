//! Turn guards, checkpoint outlets and follow-up queues shared by every host.
use jeeves_protocol::{
    RequestId, ServerNotification, TurnCheckpointedNotification, TurnStartParams, codes,
};
use jeeves_runtime::events::EventOutlet;
use jeeves_runtime::{events::EventSink, turn_host::TurnHost};
use std::sync::Arc;

pub fn checkpoint_outlet<H: TurnHost>(
    host: &H,
    sink: &dyn EventOutlet,
    turn_id: &str,
    session_id: &str,
    user_message: &str,
    run_id: Option<&str>,
    round_no: i32,
) -> jeeves_loop::CheckpointSink {
    let (checkpoints, session, user_message) = (
        host.checkpoints().clone(),
        session_id.to_string(),
        user_message.to_string(),
    );
    let (sink, turn_id) = (sink.clone_box(), turn_id.to_string());
    let run = run_id.map(str::to_string);
    let host = host.clone_host();
    Arc::new(move |cp: jeeves_loop::Checkpoint| {
        let (checkpoints, session, user_message) =
            (checkpoints.clone(), session.clone(), user_message.clone());
        let (sink, turn_id) = (sink.clone(), turn_id.clone());
        let run = run.clone();
        let host = host.clone_host();
        Box::pin(async move {
            let iterations = cp.iterations;
            let digest = jeeves_runtime::checkpoint::record(
                &checkpoints,
                &turn_id,
                &session,
                &user_message,
                run.as_deref(),
                round_no,
                cp,
            )
            .await?;
            if let Some(run_id) = run.as_deref()
                && let Err(error) = host.record_boundary(&turn_id, run_id, &digest).await
            {
                eprintln!("(jeeves) automatic Git checkpoint failed; stopping execution: {error}");
                return Err(format!("automatic Git checkpoint failed: {error}"));
            }
            sink.notification(ServerNotification::TurnCheckpointed(
                TurnCheckpointedNotification {
                    turn_id,
                    session_id: session,
                    iterations,
                },
            ));
            Ok(())
        })
    })
}

pub struct TurnGuard<'a, H: TurnHost> {
    pub host: &'a H,
    pub turn_id: String,
    pub session_id: String,
}

impl<H: TurnHost> Drop for TurnGuard<'_, H> {
    fn drop(&mut self) {
        self.host.finish_turn(&self.turn_id);
        let host = self.host.clone_host();
        let session_id = self.session_id.clone();
        tokio::spawn(async move { drain_queue(host.as_ref(), &session_id).await });
    }
}

pub async fn drain_queue<H: TurnHost + ?Sized>(host: &H, session_id: &str) {
    match host.queue().pop(session_id).await {
        Ok(Some(row)) => spawn_queued_turn(host.clone_host(), row),
        Ok(None) => {}
        Err(e) => eprintln!("(jeeves) queued instruction could not be claimed: {e}"),
    }
}

pub fn spawn_queued_turn(host: Box<dyn TurnHost>, row: jeeves_state::QueuedMessage) {
    tokio::spawn(async move {
        let session_id = row.session_id;
        let message = row.message;
        let (sink, receiver) = EventSink::channel();
        drop(receiver);

        let params = TurnStartParams {
            session_id: Some(session_id.clone()),
            message: message.clone(),
            ..TurnStartParams::default()
        };
        let id = RequestId::Number(0);
        let result = if host.is_main_session(&session_id) {
            host.submit_main(
                TurnStartParams {
                    request_id: Some(format!("queued-{}", row.id)),
                    ..params
                },
                id,
                &sink,
            )
            .await
        } else {
            host.run_turn(params, id, &sink).await
        };
        let Err(error) = result else {
            if let Err(e) = host.queue_complete(row.id).await {
                eprintln!("(jeeves) queued instruction completion could not be recorded: {e}");
                return;
            }
            drain_queue(host.as_ref(), &session_id).await;
            return;
        };

        if error.code == codes::SESSION_BUSY {
            if let Err(e) = host.queue_release(row.id).await {
                eprintln!("(jeeves) queued message could not be put back in the queue: {e}");
            }
            return;
        }

        let note = format!(
            "(this queued turn failed; review prior actions before retrying: {})",
            error.message
        );
        if let Err(e) = host
            .append_queue_failure(&message, &note, &session_id)
            .await
        {
            eprintln!("(jeeves) the queued message's failure could not be recorded either: {e}");
            return;
        }
        if let Err(e) = host.queue_complete(row.id).await {
            eprintln!(
                "(jeeves) queued instruction failure acknowledgement could not be recorded: {e}"
            );
            return;
        }
        drain_queue(host.as_ref(), &session_id).await;
    });
}

pub async fn fail_turn<H: TurnHost>(
    host: &H,
    sink: &dyn EventOutlet,
    turn_id: &str,
    run_id: Option<&str>,
    task_id: Option<&str>,
    message: &str,
) {
    jeeves_runtime::turn_failure::finish(host, sink, turn_id, run_id, task_id, message).await;
}
