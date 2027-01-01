//! Receiver session: one authenticated TLS connection from a paired peer.
//! Liveness = frames flowing; heartbeat exchanges keep idle sessions alive
//! and the idle timeout reaps dead ones (cable pulled, process killed).
//! The only application frame accepted here is ManifestBegin, which claims
//! the pending receive job — unsolicited transfers are refused explicitly
//! (fail closed, update plan §7.2).

use std::net::SocketAddr;
use std::sync::Arc;

use tokio::sync::{broadcast, watch};
use tokio_rustls::server::TlsStream;

use crate::ipc::Event;
use crate::journal::JournalHeader;
use crate::pipeline::{receive_all, PipelineError};
use crate::protocol::{read_frame, write_frame, Frame, MsgType};
use crate::scheduler::{Scheduler, SchedulerSink};
use crate::state::EngineState;

/// Receiver-side in-flight chunk cap echoed to the sender via FileBegin
/// (update plan §9.2: window negotiated per file, bounded).
pub const RECEIVER_WINDOW_MAX: usize = crate::scheduler::WINDOW_MAX as usize;

pub async fn run_receiver_session(
    st: Arc<EngineState>,
    mut tls: TlsStream<tokio::net::TcpStream>,
    fp: String,
    peer: SocketAddr,
    mut cancel: watch::Receiver<bool>,
    sched: Arc<Scheduler>,
    events: broadcast::Sender<Event>,
) {
    let idle = crate::state::SESSION_IDLE_TIMEOUT;
    loop {
        let frame = tokio::select! {
            _ = cancel.changed() => {
                if *cancel.borrow() { break; } else { continue; }
            }
            _ = tokio::time::sleep(idle) => {
                // No frames within the window: the peer is gone.
                tracing::debug!(%peer, "receiver session idle timeout");
                break;
            }
            r = read_frame(&mut tls) => match r {
                Ok(f) => f,
                Err(e) => {
                    tracing::debug!(%e, %peer, "receiver session read ended");
                    break;
                }
            }
        };
        st.touch_session(&fp).await;
        match frame.kind {
            MsgType::Heartbeat => {
                if let Ok(hb) = Frame::json(MsgType::Heartbeat, &serde_json::json!({"ok": true})) {
                    if write_frame(&mut tls, &hb).await.is_err() {
                        break;
                    }
                }
            }
            MsgType::ManifestBegin => {
                if let Err(e) = handle_manifest(&mut tls, &st, &fp, &sched, frame).await {
                    tracing::debug!(%e, %peer, "receive job ended");
                    // The session survives a failed job; the peer may retry
                    // after preparing a receive job on this side.
                }
            }
            MsgType::Goodbye => break,
            other => {
                // Fail closed on unexpected application frames.
                if let Ok(errf) = Frame::json(
                    MsgType::Error,
                    &serde_json::json!({ "code": "unexpected_frame", "kind": other as u16 }),
                ) {
                    let _ = write_frame(&mut tls, &errf).await;
                }
                let _ = events.send(Event {
                    kind: "engine_error".into(),
                    reason: format!("unexpected frame {other:?} on receiver session"),
                    ..Default::default()
                });
                break;
            }
        }
    }
    st.remove_session(&fp, "session closed").await;
}

async fn handle_manifest(
    tls: &mut TlsStream<tokio::net::TcpStream>,
    st: &Arc<EngineState>,
    fp: &str,
    sched: &Arc<Scheduler>,
    frame: Frame,
) -> Result<(), String> {
    let Some(pend) = sched.claim_receive(fp) else {
        // No prepared receive job: refuse before any payload flows.
        if let Ok(cancel_frame) = Frame::json(
            MsgType::TransferCancel,
            &serde_json::json!({
                "reason": "no pending receive job on this engine; prepare one before sending"
            }),
        ) {
            let _ = write_frame(tls, &cancel_frame).await;
        }
        st.publish(Event {
            kind: "engine_error".into(),
            reason: "transfer refused: no pending receive job prepared".into(),
            ..Default::default()
        });
        return Err("no pending receive job".into());
    };
    let job_id = pend.job_id.clone();
    let ctrl = pend.ctrl.clone();
    let progress = pend.progress.clone();

    let meta: serde_json::Value =
        serde_json::from_slice(&frame.payload).map_err(|e| format!("manifest meta: {e}"))?;
    let sender_chunk = meta
        .get("chunk_size")
        .and_then(|v| v.as_u64())
        .unwrap_or(pend.chunk_size_mib.max(1) as u64) as usize;
    let chunk = sender_chunk.clamp(64 << 10, 64 << 20);

    if sched.transition(&job_id, "preparing", "").is_none() {
        return Err("receive job canceled before start".into());
    }
    let header = JournalHeader {
        job_id: job_id.clone(),
        direction: "receive".into(),
        dest_root: pend.dest_root.display().to_string(),
        source_root: String::new(),
        chunk_size_mib: pend.chunk_size_mib.max(1),
        manifest_digest: meta
            .get("manifest_digest")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        created_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    };
    if sched.transition(&job_id, "running", "").is_none() {
        return Err("receive job canceled before start".into());
    }

    let sink = SchedulerSink::new(&job_id, progress.clone(), st.events.clone());
    let result = receive_all(
        tls,
        &pend.dest_root,
        &pend.journal_dir,
        header,
        chunk,
        &Arc::new(sink),
        &ctrl.cancel.1,
        &ctrl.pause.1,
        Some(meta),
        &pend.conflict_policy,
        Some(ctrl.conflict.clone()),
    )
    .await;

    match result {
        Ok(()) => {
            sched.transition(&job_id, "completed", "");
        }
        Err(PipelineError::Canceled) => {
            sched.transition(&job_id, "canceled", "canceled by user");
        }
        Err(e) => {
            sched.transition(&job_id, "failed", &format!("receive: {e}"));
        }
    }
    Ok(())
}
