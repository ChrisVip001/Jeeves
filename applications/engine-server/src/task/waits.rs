//! Provide the workbench timer, connector ports and execution slot to an Engine wait.
use crate::{EventSink, Server};
use jeeves_runtime::waits::{Poll, Wake};
use jeeves_state::external_waits::ExternalWaits;

pub(crate) fn arm(server: Server, sink: EventSink, wait: Wake) {
    tokio::spawn(async move {
        let mut next_poll = tokio::time::Instant::now();
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let task = match server.engine.tasks.get(wait.task_id()).await {
                Ok(Some(task)) => task,
                Ok(None) => return,
                Err(error) => {
                    eprintln!("(jeeves) wait task unavailable: {error}");
                    continue;
                }
            };
            let coding = super::worktree::owned(&server.settings().home, Some(&task)).is_some();
            match wait.poll(&server.engine.pool, coding).await {
                Ok(Poll::Inactive) => return,
                Ok(Poll::Reviewed(reason)) => {
                    if let Ok(Some(current)) = server.engine.tasks.get(wait.task_id()).await {
                        super::notify(&sink, &current, Some(&reason));
                    }
                    return;
                }
                Ok(Poll::Ready(cp))
                    if server.resolved().is_some()
                        && server.active_turns(Some(wait.session_id())).is_empty() =>
                {
                    if crate::resume::resume_turn(&server, &sink, cp, Some(wait.clone())).await {
                        return;
                    }
                }
                Ok(Poll::AwaitInput(input)) if tokio::time::Instant::now() >= next_poll => {
                    if let Some(kind) = crate::connector_wait::kind(&input.source, &input.event_key)
                    {
                        next_poll = tokio::time::Instant::now() + std::time::Duration::from_mins(1);
                        let rows = ExternalWaits::new(server.engine.pool.clone());
                        if crate::connector_wait::poll(&server, &rows, &input, kind)
                            .await
                            .is_err()
                        {
                            eprintln!(
                                "(jeeves) connector poll failed for {}; wait retained",
                                wait.task_id()
                            );
                        }
                    }
                }
                Ok(_) => (),
                Err(error) => eprintln!(
                    "(jeeves) cannot evaluate wait for {}: {error}",
                    wait.task_id()
                ),
            }
        }
    });
}
