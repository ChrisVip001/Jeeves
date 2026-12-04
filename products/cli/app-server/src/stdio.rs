//! Assemble the personal Runtime's stdio service and drain host workers at shutdown.
use crate::{Server, handle};
use anyhow::Result;

pub async fn run_stdio(server: Server) -> Result<()> {
    let service = jeeves_runtime::stdio::Stdio::open();
    {
        let server = server.clone();
        let sink = service.sink();
        tokio::spawn(async move {
            if server
                .settings()
                .behavior
                .as_ref()
                .is_none_or(|b| b.recovery)
            {
                crate::resume::reconcile(&server, &sink).await;
                crate::task::dispatch::kick(server, Box::new(sink));
            }
        });
    }

    let renewal = tokio::spawn(crate::mcp_renewal::run(server.clone()));
    let (stop_recurring, drain) = tokio::sync::watch::channel(false);
    let (weekly_host, weekly_sink) = (server.clone(), service.sink());
    let weekly = server.host.extension.responsibility_worker(
        Box::new(weekly_host),
        Box::new(weekly_sink),
        drain,
    );
    let read = service
        .serve(|request, sink| {
            let server = server.clone();
            async move { handle(&server, request, sink).await }
        })
        .await;
    renewal.abort();
    let _ = renewal.await;
    stop_recurring.send_replace(true);
    let mut weekly = weekly;
    if tokio::time::timeout(std::time::Duration::from_secs(12), &mut weekly)
        .await
        .is_err()
    {
        eprintln!("(jeeves) responsibility drain elapsed; interrupted work will require review");
        weekly.abort();
        let _ = weekly.await;
    }
    service.close().await;
    server.stop_memory_worker().await;
    server.host.mcp.close().await;
    read
}
