//! Control-channel server: accepts the Go parent's client connection on
//! the user-scoped endpoint (named pipe on Windows, unix socket in dev).

use std::sync::Arc;

use crate::control::serve_session;
use crate::state::EngineState;

#[cfg(unix)]
pub async fn serve_control(pipe_path: &str, st: Arc<EngineState>) -> Result<(), String> {
    use tokio::net::UnixListener;
    // Remove a stale socket from a crashed previous instance.
    let _ = std::fs::remove_file(pipe_path);
    let listener = UnixListener::bind(pipe_path)
        .map_err(|e| format!("bind control socket {pipe_path}: {e}"))?;
    tracing::info!(path = %pipe_path, "control socket listening");
    loop {
        match listener.accept().await {
            Ok((mut sock, _)) => {
                let st = st.clone();
                tokio::spawn(async move {
                    if let Err(e) = serve_session(&mut sock, st).await {
                        tracing::debug!(%e, "control session ended");
                    }
                });
            }
            Err(e) => {
                tracing::warn!(%e, "control accept failed");
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        }
    }
}

#[cfg(windows)]
pub async fn serve_control(pipe_path: &str, st: Arc<EngineState>) -> Result<(), String> {
    // tokio named pipe server; per-user pipe name, first-instance claim
    // prevents a hijacked pre-existing pipe (brief §17.1).
    use tokio::net::windows::named_pipe::ServerOptions;
    let mut server = ServerOptions::new()
        .first_pipe_instance(true)
        .open(pipe_path)
        .map_err(|e| format!("create control pipe {pipe_path}: {e}"))?;
    tracing::info!(path = %pipe_path, "control pipe listening");
    loop {
        server
            .connect()
            .await
            .map_err(|e| format!("pipe connect: {e}"))?;
        let client = server;
        let st = st.clone();
        tokio::spawn(async move {
            let mut client = client;
            if let Err(e) = serve_session(&mut client, st).await {
                tracing::debug!(%e, "control session ended");
            }
        });
        // Queue the next listening instance for subsequent clients.
        server = ServerOptions::new()
            .open(pipe_path)
            .map_err(|e| format!("pipe create: {e}"))?;
    }
}
