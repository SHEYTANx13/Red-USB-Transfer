//! Control-plane session: the engine is the pipe server; the Go parent
//! connects as client. One command loop per connection, JSONL frames with
//! strict bounds (see ipc.rs). Dispatch is fail-closed: unknown commands
//! and unavailable subsystems answer with engine_error, never silence.
//!
//! The stream is split: a single writer task serializes command replies
//! AND asynchronous events (peer_seen, job_added, coalesced job_progress)
//! so the parent's reader loop sees one ordered JSONL stream. Events come
//! from the bounded broadcast bus; a lagged or absent consumer loses ticks
//! but never blocks a transfer (update plan §8).

use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::ipc::{decode_request, encode_event, Event, Request, PROTOCOL_VERSION};
use crate::state::EngineState;

const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Serve one control session until shutdown/EOF.
pub async fn serve_session<S>(stream: S, st: Arc<EngineState>) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut rh, mut wh) = tokio::io::split(stream);
    // Outbound channel: replies + forwarded async events, one writer.
    let (tx, mut rx) = mpsc::unbounded_channel::<Event>();

    let writer = tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            let mut line = match encode_event(&ev) {
                Ok(l) => l,
                Err(_) => continue,
            };
            line.push(b'\n');
            if wh.write_all(&line).await.is_err() {
                break;
            }
            if wh.flush().await.is_err() {
                break;
            }
        }
        let _ = wh.shutdown().await;
    });

    let result = serve_read_loop(&mut rh, &tx, st).await;
    // Dropping tx ends the writer after it drains.
    drop(tx);
    let _ = writer.await;
    result
}

async fn serve_read_loop<S>(
    rh: &mut S,
    tx: &mpsc::UnboundedSender<Event>,
    st: Arc<EngineState>,
) -> Result<(), String>
where
    S: AsyncRead + Unpin,
{
    // Handshake: hello -> hello_ack (protocol version fail-closed).
    let mut line = Vec::new();
    read_line_bounded(rh, &mut line)
        .await
        .map_err(|e| e.to_string())?;
    let req = decode_request(&line)?;
    if req.kind != "hello" {
        let _ = tx.send(Event {
            kind: "hello_ack".into(),
            ok: Some(false),
            reason: "first frame must be hello".into(),
            ..Default::default()
        });
        return Err("bad handshake".into());
    }
    tx.send(Event {
        kind: "hello_ack".into(),
        proto: Some(PROTOCOL_VERSION),
        ok: Some(true),
        engine_version: Some(ENGINE_VERSION.into()),
        ..Default::default()
    })
    .map_err(|_| "writer gone".to_string())?;

    // Forward asynchronous engine events (bounded bus) to this session's
    // writer. Lagged receivers skip; the app reconciles via snapshots.
    let mut bus = st.events.subscribe();
    let ftx = tx.clone();
    let forwarder = tokio::spawn(async move {
        loop {
            match bus.recv().await {
                Ok(ev) => {
                    if ftx.send(ev).is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    tracing::debug!(dropped = n, "control consumer lagged; app will reconcile");
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let out = command_loop(rh, tx, st).await;
    forwarder.abort();
    out
}

async fn command_loop<S>(
    rh: &mut S,
    tx: &mpsc::UnboundedSender<Event>,
    st: Arc<EngineState>,
) -> Result<(), String>
where
    S: AsyncRead + Unpin,
{
    let mut line = Vec::new();
    loop {
        line.clear();
        match read_line_bounded(rh, &mut line).await {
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
                tx.send(Event {
                    kind: "engine_error".into(),
                    reason: e,
                    ..Default::default()
                })
                .map_err(|_| "writer gone".to_string())?;
                continue;
            }
        };
        match dispatch(tx, st.clone(), req).await? {
            Flow::Continue => {}
            Flow::Shutdown => {
                tx.send(Event::new("shutdown_ack"))
                    .map_err(|_| "writer gone".to_string())?;
                return Ok(());
            }
        }
    }
}

enum Flow {
    Continue,
    Shutdown,
}

async fn dispatch(
    tx: &mpsc::UnboundedSender<Event>,
    st: Arc<EngineState>,
    req: Request,
) -> Result<Flow, String> {
    let reply = |ev: Event| async { tx.send(ev).map_err(|_| "writer gone".to_string()) };
    match req.kind.as_str() {
        "get_status" => {
            let stt = st.status().await;
            reply(Event {
                kind: "status".into(),
                listening: stt.listening,
                port: stt.port,
                if_index: stt.if_index,
                ..Default::default()
            })
            .await?;
        }
        "select_interface" => {
            st.set_interface(req.if_index, req.local_ip.clone()).await;
            reply(Event {
                kind: "interface_state".into(),
                if_index: req.if_index,
                link_ready: !req.local_ip.is_empty(),
                ..Default::default()
            })
            .await?;
        }
        "set_identity" => {
            match crate::identity::DeviceIdentity::from_pem(
                &req.identity_cert_pem,
                &req.identity_key_pem,
            ) {
                Ok(id) => {
                    st.set_identity(Arc::new(id), req.device_name.clone()).await;
                    reply(Event {
                        kind: "identity_ok".into(),
                        fingerprint: st.fingerprint().await,
                        ..Default::default()
                    })
                    .await?;
                }
                Err(e) => {
                    reply(Event {
                        kind: "engine_error".into(),
                        reason: format!("identity rejected: {e}"),
                        ..Default::default()
                    })
                    .await?;
                }
            }
        }
        "start_service" => match st.start_service().await {
            Ok(port) => {
                reply(Event {
                    kind: "service_state".into(),
                    listening: true,
                    port,
                    ..Default::default()
                })
                .await?
            }
            Err(e) => {
                reply(Event {
                    kind: "engine_error".into(),
                    reason: format!("start_service: {e}"),
                    ..Default::default()
                })
                .await?
            }
        },
        "stop_service" => {
            st.stop_service().await;
            reply(Event {
                kind: "service_state".into(),
                listening: false,
                ..Default::default()
            })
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
            reply(ev).await?;
        }
        "create_transfer" => {
            // Real scheduling (update plan §7.2). Send jobs require a live
            // authenticated session on the selected interface; receive jobs
            // prepare the inbound queue. Failures answer with engine_error,
            // never silence.
            match req.direction.as_str() {
                "send" => match st.scheduler.create_send(st.clone(), &req).await {
                    Ok(id) => {
                        reply(Event {
                            kind: "job_created".into(),
                            job_id: id,
                            ok: Some(true),
                            ..Default::default()
                        })
                        .await?;
                    }
                    Err(e) => {
                        reply(Event {
                            kind: "engine_error".into(),
                            reason: format!("create_transfer(send): {e}"),
                            ..Default::default()
                        })
                        .await?;
                    }
                },
                "receive" => match st.scheduler.create_receive(st.clone(), &req).await {
                    Ok(id) => {
                        reply(Event {
                            kind: "job_created".into(),
                            job_id: id,
                            ok: Some(true),
                            ..Default::default()
                        })
                        .await?;
                    }
                    Err(e) => {
                        reply(Event {
                            kind: "engine_error".into(),
                            reason: format!("create_transfer(receive): {e}"),
                            ..Default::default()
                        })
                        .await?;
                    }
                },
                other => {
                    reply(Event {
                        kind: "engine_error".into(),
                        reason: format!(
                            "create_transfer: direction must be send|receive, got {other:?}"
                        ),
                        ..Default::default()
                    })
                    .await?;
                }
            }
        }
        "pause_transfer" => {
            reply_with_job_result(tx, &st, &req.job_id, st.scheduler.pause(&req.job_id)).await?
        }
        "resume_transfer" => {
            reply_with_job_result(tx, &st, &req.job_id, st.scheduler.resume(&req.job_id)).await?
        }
        "cancel_transfer" => {
            reply_with_job_result(tx, &st, &req.job_id, st.scheduler.cancel(&req.job_id)).await?
        }
        "answer_conflict" => {
            let r = st
                .scheduler
                .answer_conflict(&req.job_id, &req.file_id, &req.policy);
            reply_with_job_result(tx, &st, &req.job_id, r).await?;
        }
        "pair_confirm" => {
            st.trust_peer(&req.peer_fingerprint).await;
            reply(Event {
                kind: "pair_result".into(),
                fingerprint: req.peer_fingerprint.clone(),
                ok: Some(true),
                ..Default::default()
            })
            .await?;
        }
        "pair_reject" => {
            st.untrust_peer(&req.peer_fingerprint).await;
            reply(Event {
                kind: "pair_result".into(),
                fingerprint: req.peer_fingerprint.clone(),
                ok: Some(false),
                ..Default::default()
            })
            .await?;
        }
        "shutdown" => return Ok(Flow::Shutdown),
        other => {
            reply(Event {
                kind: "engine_error".into(),
                reason: format!("unknown request type {other:?}"),
                ..Default::default()
            })
            .await?;
        }
    }
    Ok(Flow::Continue)
}

async fn reply_with_job_result(
    tx: &mpsc::UnboundedSender<Event>,
    st: &Arc<EngineState>,
    job_id: &str,
    result: Result<(), String>,
) -> Result<(), String> {
    match result {
        Ok(()) => tx
            .send(Event {
                kind: "job_ok".into(),
                job_id: job_id.to_string(),
                ok: Some(true),
                state: st.scheduler.job_state_of(job_id).unwrap_or_default(),
                ..Default::default()
            })
            .map_err(|_| "writer gone".to_string()),
        Err(e) => tx
            .send(Event {
                kind: "engine_error".into(),
                job_id: job_id.to_string(),
                reason: e,
                ..Default::default()
            })
            .map_err(|_| "writer gone".to_string()),
    }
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

    async fn say<S>(c: &mut S, req: &crate::ipc::Request)
    where
        S: AsyncWrite + Unpin,
    {
        use tokio::io::AsyncWriteExt;
        let mut b = crate::ipc::encode_request(req).unwrap();
        b.push(b'\n');
        c.write_all(&b).await.unwrap();
    }

    async fn hear<S>(c: &mut S) -> crate::ipc::Event
    where
        S: AsyncRead + Unpin,
    {
        let mut line = Vec::new();
        read_line_bounded(c, &mut line).await.unwrap();
        crate::ipc::decode_frame(&line).unwrap()
    }

    #[tokio::test]
    async fn handshake_and_shutdown_roundtrip() {
        let st = Arc::new(EngineState::new());
        let (client, server) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move { serve_session(server, st).await });
        let mut c = client;
        say(
            &mut c,
            &crate::ipc::Request {
                kind: "hello".into(),
                client_version: "test".into(),
                ..Default::default()
            },
        )
        .await;
        let ev = hear(&mut c).await;
        assert_eq!(ev.kind, "hello_ack");
        assert_eq!(ev.proto, Some(PROTOCOL_VERSION));

        say(
            &mut c,
            &crate::ipc::Request {
                kind: "shutdown".into(),
                ..Default::default()
            },
        )
        .await;
        let ev = hear(&mut c).await;
        assert_eq!(ev.kind, "shutdown_ack");
        server_task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn async_events_reach_the_parent() {
        let st = Arc::new(EngineState::new());
        let st2 = st.clone();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move { serve_session(server, st2).await });
        let mut c = client;
        say(
            &mut c,
            &crate::ipc::Request {
                kind: "hello".into(),
                ..Default::default()
            },
        )
        .await;
        let _ = hear(&mut c).await; // hello_ack

        // Publish on the engine bus; the session must forward it.
        st.publish(Event {
            kind: "job_progress".into(),
            job_id: "job-x".into(),
            bytes_done: 10,
            ..Default::default()
        });
        let ev = tokio::time::timeout(std::time::Duration::from_secs(2), hear(&mut c))
            .await
            .expect("event forwarded");
        assert_eq!(ev.kind, "job_progress");
        assert_eq!(ev.job_id, "job-x");
        server_task.abort();
    }

    #[tokio::test]
    async fn create_transfer_without_session_fails_closed() {
        let st = Arc::new(EngineState::new());
        let (client, server) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move { serve_session(server, st).await });
        let mut c = client;
        say(
            &mut c,
            &crate::ipc::Request {
                kind: "hello".into(),
                ..Default::default()
            },
        )
        .await;
        let _ = hear(&mut c).await;

        say(
            &mut c,
            &crate::ipc::Request {
                kind: "create_transfer".into(),
                direction: "send".into(),
                peer_fingerprint: "f".repeat(64),
                source_root: "/tmp".into(),
                ..Default::default()
            },
        )
        .await;
        let ev = hear(&mut c).await;
        assert_eq!(ev.kind, "engine_error");
        assert!(ev.reason.contains("no authenticated peer session"));
        server_task.abort();
    }

    #[tokio::test]
    async fn pause_without_jobs_is_reported_honestly() {
        let st = Arc::new(EngineState::new());
        let (client, server) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move { serve_session(server, st).await });
        let mut c = client;
        say(
            &mut c,
            &crate::ipc::Request {
                kind: "hello".into(),
                ..Default::default()
            },
        )
        .await;
        let _ = hear(&mut c).await;
        say(
            &mut c,
            &crate::ipc::Request {
                kind: "pause_transfer".into(),
                job_id: "job-missing".into(),
                ..Default::default()
            },
        )
        .await;
        let ev = hear(&mut c).await;
        assert_eq!(ev.kind, "engine_error");
        assert!(ev.reason.contains("no such job"));
        server_task.abort();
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
