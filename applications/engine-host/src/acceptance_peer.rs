//! Optional acceptance peer selected by the Runtime operator before any model runs.
use std::{path::PathBuf, sync::Arc};

pub(crate) type AcceptancePeer = Arc<dyn Fn(PathBuf) -> jeeves_loop::CompletionCheck + Send + Sync>;

#[cfg(unix)]
pub(crate) async fn connect() -> Option<AcceptancePeer> {
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::UnixStream,
        sync::Mutex,
        time::timeout,
    };

    let socket = PathBuf::from(std::env::var_os("JEEVES_ACCEPTANCE_SOCKET")?);
    if !socket.is_absolute() {
        eprintln!("(jeeves) acceptance peer requires an absolute socket path");
        return None;
    }
    let Ok(Ok(stream)) = timeout(Duration::from_secs(2), UnixStream::connect(socket)).await else {
        eprintln!("(jeeves) acceptance peer unavailable at boot; running without early acceptance");
        return None;
    };
    let stream = Arc::new(Mutex::new(Some(stream)));
    Some(Arc::new(move |cwd| {
        let stream = stream.clone();
        Arc::new(move || {
            let stream = stream.clone();
            let cwd = cwd.clone();
            Box::pin(async move {
                let Ok(mut request) = serde_json::to_vec(&cwd) else {
                    return false;
                };
                request.push(b'\n');
                let mut stored = stream.lock().await;
                let Some(mut peer) = stored.take() else {
                    return false;
                };
                let verdict = timeout(Duration::from_secs(20), async {
                    peer.write_all(&request).await?;
                    let mut reply = [0; 2];
                    peer.read_exact(&mut reply).await?;
                    Ok::<_, std::io::Error>(reply)
                })
                .await;
                match verdict {
                    Ok(Ok(reply @ ([b'0', b'\n'] | [b'1', b'\n']))) => {
                        *stored = Some(peer);
                        reply[0] == b'1'
                    }
                    _ => {
                        eprintln!(
                            "(jeeves) acceptance peer disconnected; continuing without a verdict"
                        );
                        false
                    }
                }
            })
        })
    }))
}

#[cfg(not(unix))]
pub(crate) async fn connect() -> Option<AcceptancePeer> {
    None
}
