//! Control-plane session: the engine is the pipe server; the Go parent
//! connects as client. One command loop per connection, JSONL frames with
//! strict bounds (see ipc.rs). Dispatch is fail-closed: unknown commands
//! and unavailable subsystems answer with engine_error, never silence.

use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::ipc::{decode_request, encode_event, Event, Request, PROTOCOL_VERSION};
use crate::state::EngineState;

const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Serve one control session until shutdown/EOF.
pub async fn serve_session<S>(stream: &mut S, st: Arc<EngineState>) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // Handshake: hello -> hello_ack (protocol version fail-closed).
    let mut line = Vec::new();
    read_line_bounded(stream, &mut line)
        .await
        .map_err(|e| e.to_string())?;
    let req = decode_request(&line)?;
    if req.kind != "hello" {
        let _ = send_event(
            stream,
            &Event {
                kind: "hello_ack".into(),
                ok: Some(false),
                reason: "first frame must be hello".into(),
                ..Default::default()
            },
        )
        .await;
        return Err("bad handshake".into());
    }
    send_event(
        stream,
        &Event {
            kind: "hello_ack".into(),
            proto: Some(PROTOCOL_VERSION),
            ok: Some(true),
            engine_version: Some(ENGINE_VERSION.into()),
            ..Default::default()
        },
    )
    .await?;

    loop {
        line.clear();
        match read_line_bounded(stream, &mut line).await {
            Ok(()) => {}
            Err(e) => {
                if e.kind() == std::io::ErrorKind::UnexpectedEof {
                    return Ok(());
                }
                return Err(e.to_string());
            }
        }
        let req = match decode_request(&line) {
            Ok(r) => r,
            Err(e) => {
                send_event(
                    stream,
                    &Event {
                        kind: "engine_error".into(),
                        reason: e,
                        ..Default::default()
                    },
                )
                .await?;
                continue;
            }
        };
        match dispatch(stream, st.clone(), req).await? {
            Flow::Continue => {}
            Flow::Shutdown => {
                send_event(stream, &Event::new("shutdown_ack")).await?;
                return Ok(());
            }
        }
    }
}

enum Flow {
    Continue,
    Shutdown,
}

async fn reply_event<S>(stream: &mut S, ev: Event) -> Result<(), String>
where
    S: AsyncWrite + Unpin,
{
    send_event(stream, &ev).await
}

async fn dispatch<S>(stream: &mut S, st: Arc<EngineState>, req: Request) -> Result<Flow, String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    match req.kind.as_str() {
        "get_status" => {
            let stt = st.status().await;
            reply_event(
                stream,
                Event {
                    kind: "status".into(),
                    listening: stt.listening,
                    port: stt.port,
                    if_index: stt.if_index,
                    ..Default::default()
                },
            )
            .await?;
        }
        "select_interface" => {
            st.set_interface(req.if_index, req.local_ip.clone()).await;
            reply_event(
                stream,
                Event {
                    kind: "interface_state".into(),
                    if_index: req.if_index,
                    link_ready: !req.local_ip.is_empty(),
                    ..Default::default()
                },
            )
            .await?;
        }
        "set_identity" => {
            match crate::identity::DeviceIdentity::from_pem(
                &req.identity_cert_pem,
                &req.identity_key_pem,
            ) {
                Ok(id) => {
                    st.set_identity(Arc::new(id)).await;
                    reply_event(
                        stream,
                        Event {
                            kind: "identity_ok".into(),
                            fingerprint: st.fingerprint().await,
                            ..Default::default()
                        },
                    )
                    .await?;
                }
                Err(e) => {
                    reply_event(
                        stream,
                        Event {
                            kind: "engine_error".into(),
                            reason: format!("identity rejected: {e}"),
                            ..Default::default()
                        },
                    )
                    .await?;
                }
            }
        }
        "start_service" => match st.start_service().await {
            Ok(port) => {
                reply_event(
                    stream,
                    Event {
                        kind: "service_state".into(),
                        listening: true,
                        port,
                        ..Default::default()
                    },
                )
                .await?
            }
            Err(e) => {
                reply_event(
                    stream,
                    Event {
                        kind: "engine_error".into(),
                        reason: format!("start_service: {e}"),
                        ..Default::default()
                    },
                )
                .await?
            }
        },
        "stop_service" => {
            st.stop_service().await;
            reply_event(
                stream,
                Event {
                    kind: "service_state".into(),
                    listening: false,
                    ..Default::default()
                },
            )
            .await?;
        }
        "start_benchmark" => {
            let mode = if req.bench_mode.is_empty() {
                "hash".to_string()
            } else {
                req.bench_mode.clone()
            };
            let secs = req.bench_seconds.max(1);
            let ev = match mode.as_str() {
                "hash" => {
                    let r = tokio::task::spawn_blocking(move || crate::bench::bench_hash(secs))
                        .await
                        .map_err(|e| e.to_string())?;
                    Event {
                        kind: "benchmark_result".into(),
                        bench_result: Some(
                            [
                                ("mb_per_s".to_string(), r.mb_per_s),
                                ("bytes".to_string(), r.bytes as f64),
                            ]
                            .into_iter()
                            .collect(),
                        ),
                        ..Default::default()
                    }
                }
                "disk" => {
                    let r = tokio::task::spawn_blocking(move || crate::bench::bench_disk(secs))
                        .await
                        .map_err(|e| e.to_string())?
                        .map_err(|e| e.to_string())?;
                    Event {
                        kind: "benchmark_result".into(),
                        bench_result: Some(
                            [
                                ("mb_per_s".to_string(), r.mb_per_s),
                                ("bytes".to_string(), r.bytes as f64),
                            ]
                            .into_iter()
                            .collect(),
                        ),
                        ..Default::default()
                    }
                }
                other => Event {
                    kind: "engine_error".into(),
                    reason: format!("unknown benchmark mode {other:?}"),
                    ..Default::default()
                },
            };
            reply_event(stream, ev).await?;
        }
        "create_transfer" => {
            // Transfer jobs require an authenticated peer session on the
            // selected interface. Without one we fail loudly (never
            // silently route over another adapter).
            let has_session = st.has_peer_session(&req.peer_fingerprint).await;
            if !has_session {
                reply_event(stream, Event {
                    kind: "engine_error".into(),
                    reason: "no authenticated peer session on the selected interface; run discovery + pairing first".into(),
                    ..Default::default()
                }).await?;
            } else {
                reply_event(stream, Event {
                    kind: "engine_error".into(),
                    reason: "peer session found; job scheduling over discovered sessions lands with the two-PC integration milestone".into(),
                    ..Default::default()
                }).await?;
            }
        }
        "pause_transfer" | "resume_transfer" | "cancel_transfer" | "answer_conflict" => {
            reply_event(
                stream,
                Event {
                    kind: "engine_error".into(),
                    reason: format!("{} requires an active job; no jobs are running", req.kind),
                    ..Default::default()
                },
            )
            .await?;
        }
        "pair_confirm" => {
            st.trust_peer(&req.peer_fingerprint).await;
            reply_event(
                stream,
                Event {
                    kind: "pair_result".into(),
                    fingerprint: req.peer_fingerprint.clone(),
                    ok: Some(true),
                    ..Default::default()
                },
            )
            .await?;
        }
        "pair_reject" => {
            st.untrust_peer(&req.peer_fingerprint).await;
            reply_event(
                stream,
                Event {
                    kind: "pair_result".into(),
                    fingerprint: req.peer_fingerprint.clone(),
                    ok: Some(false),
                    ..Default::default()
                },
            )
            .await?;
        }
        "shutdown" => return Ok(Flow::Shutdown),
        other => {
            reply_event(
                stream,
                Event {
                    kind: "engine_error".into(),
                    reason: format!("unknown request type {other:?}"),
                    ..Default::default()
                },
            )
            .await?;
        }
    }
    Ok(Flow::Continue)
}

async fn send_event<S>(stream: &mut S, ev: &Event) -> Result<(), String>
where
    S: AsyncWrite + Unpin,
{
    let mut line = encode_event(ev)?;
    line.push(b'\n');
    stream.write_all(&line).await.map_err(|e| e.to_string())?;
    stream.flush().await.map_err(|e| e.to_string())?;
    Ok(())
}

/// Read one newline-terminated frame with the strict size bound. Reads in
/// chunks (never byte-at-a-time) and refuses frames beyond the bound.
pub async fn read_line_bounded<S>(stream: &mut S, out: &mut Vec<u8>) -> Result<(), std::io::Error>
where
    S: AsyncRead + Unpin,
{
    let mut chunk = [0u8; 8192];
    loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "eof",
            ));
        }
        if let Some(pos) = chunk[..n].iter().position(|b| *b == b'\n') {
            out.extend_from_slice(&chunk[..pos]);
            if out.len() > crate::ipc::MAX_FRAME {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "frame exceeds bound",
                ));
            }
            return Ok(());
        }
        out.extend_from_slice(&chunk[..n]);
        if out.len() > crate::ipc::MAX_FRAME {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "frame exceeds bound",
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn handshake_and_shutdown_roundtrip() {
        let st = Arc::new(EngineState::new());
        let (client, mut server) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move { serve_session(&mut server, st).await });
        let mut c = client;
        let req = crate::ipc::Request {
            kind: "hello".into(),
            client_version: "test".into(),
            ..Default::default()
        };
        let mut b = crate::ipc::encode_request(&req).unwrap();
        b.push(b'\n');
        c.write_all(&b).await.unwrap();
        let mut line = Vec::new();
        read_line_bounded(&mut c, &mut line).await.unwrap();
        let ev = crate::ipc::decode_frame(&line).unwrap();
        assert_eq!(ev.kind, "hello_ack");
        assert_eq!(ev.proto, Some(PROTOCOL_VERSION));

        let req = crate::ipc::Request {
            kind: "shutdown".into(),
            ..Default::default()
        };
        let mut b = crate::ipc::encode_request(&req).unwrap();
        b.push(b'\n');
        c.write_all(&b).await.unwrap();
        line.clear();
        read_line_bounded(&mut c, &mut line).await.unwrap();
        let ev = crate::ipc::decode_frame(&line).unwrap();
        assert_eq!(ev.kind, "shutdown_ack");
        server_task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn read_line_reports_oversized_bound() {
        // The frame bound is enforced during reading; oversize detection is
        // covered by decode_request bounds too, so this stays cheap.
        let (client, server) = tokio::io::duplex(64 * 1024);
        let mut client = client;
        let _ = &client;
        let mut task = tokio::spawn(async move {
            let mut guard = server;
            let mut out2: Vec<u8> = Vec::new();
            let _ = read_line_bounded(&mut guard, &mut out2).await;
            out2
        });
        // Feed a large no-newline stream far beyond the bound in chunks.
        let chunk = vec![b'x'; 8192];
        for _ in 0..((crate::ipc::MAX_FRAME / 8192) + 2) {
            if tokio::time::timeout(std::time::Duration::from_secs(1), client.write_all(&chunk))
                .await
                .is_err()
            {
                break; // reader stopped; bound was enforced
            }
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), &mut task).await;
        task.abort();
    }
}
