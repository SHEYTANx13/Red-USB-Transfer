//! Sender/receiver transfer pipelines (brief §5, §17.5; update plan §9.2):
//! sequential per-file streaming with per-chunk BLAKE3 verification, a
//! BOUNDED negotiated chunk window (sender may keep up to `window` chunks
//! in flight; the receiver still writes strictly in order and checkpoints
//! only contiguous verified progress), durable commit, journal-driven
//! resume, pause (backpressure, never data loss) and conflict gating.
//! Concurrency defaults are deliberately conservative; tuning happens only
//! with hardware benchmark evidence (§17.6).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite};
use tokio::sync::watch;

use crate::journal::{Journal, JournalHeader, JournalProgress, JournalRecord};
use crate::pathcheck::{resolve_under_root, ManifestEntry};
use crate::protocol::{
    decode_chunk, encode_chunk, read_frame, write_frame, ChunkAck, Frame, FrameError, MsgType,
};
use crate::store::{validate_staged, StagingFile};

impl From<FrameError> for PipelineError {
    fn from(e: FrameError) -> Self {
        PipelineError::Protocol(e.to_string())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PipelineError {
    #[error("protocol violation: {0}")]
    Protocol(String),
    #[error("digest mismatch for file {0}")]
    DigestMismatch(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("canceled")]
    Canceled,
}

pub trait ProgressSink: Send + Sync {
    fn file_started(&self, _entry: &ManifestEntry) {}
    fn file_progress(&self, _entry: &ManifestEntry, _done: u64) {}
    fn file_done(&self, _entry: &ManifestEntry, _committed: bool) {}
    /// A collision needs the user's decision (policy "ask"); the gate
    /// receives the answer via the scheduler (update plan §7.2).
    fn conflict_parked(&self, _file_id: &str, _path: &str) {}
}

/// Sender-side receive of one ack/result frame with cancel handling.
async fn await_ack<S>(
    stream: &mut S,
    cancel: &watch::Receiver<bool>,
) -> Result<Frame, PipelineError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut cancel = cancel.clone();
    // A dropped cancel sender means "cancellation not possible" (selftest
    // placeholders, detached jobs): the cancellation arm is disabled and we
    // simply wait for the frame. No recursion.
    let frame = tokio::select! {
        r = cancel.changed(), if cancel.has_changed().is_ok() => {
            if r.is_ok() && *cancel.borrow() {
                // Tell the receiver we are stopping (best effort).
                let _ = write_frame(stream, &Frame::json(MsgType::TransferCancel,
                    &serde_json::json!({"reason": "sender canceled"}))
                    .map_err(|e| PipelineError::Protocol(e.to_string()))?).await;
                return Err(PipelineError::Canceled);
            }
            read_frame(stream).await?
        }
        f = read_frame(stream) => f?,
    };
    Ok(frame)
}

/// Block while paused; wakes on resume or cancel (update plan §7.2: pause
/// stops scheduling new chunks; TCP backpressure propagates to the sender).
async fn wait_if_paused(
    pause: &watch::Receiver<bool>,
    cancel: &watch::Receiver<bool>,
) -> Result<(), PipelineError> {
    if !*pause.borrow() {
        return Ok(());
    }
    let mut p = pause.clone();
    let mut cancel = cancel.clone();
    loop {
        if *cancel.borrow() {
            return Err(PipelineError::Canceled);
        }
        if !*p.borrow() {
            return Ok(());
        }
        // Closed channels never fire changed(); disable those arms (and take
        // the `else` branch when both are closed) instead of busy-looping.
        tokio::select! {
            r = p.changed(), if p.has_changed().is_ok() => {
                if r.is_err() { return Ok(()); }
            }
            _ = cancel.changed(), if cancel.has_changed().is_ok() => {}
            else => { return Ok(()); }
        }
    }
}

/// Send all manifest entries over a framed TLS stream (stop-and-wait
/// compatibility wrapper: window 1, never paused). Used by tests and the
/// selftest; the scheduler path uses `send_all_ctrl`.
pub async fn send_all<S, P>(
    stream: &mut S,
    source_root: &Path,
    entries: &[ManifestEntry],
    chunk_size: usize,
    progress: &Arc<P>,
    cancel: &watch::Receiver<bool>,
) -> Result<(), PipelineError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    P: ProgressSink + 'static,
{
    let (pause_tx, pause_rx) = watch::channel(false);
    let _ = pause_tx; // never paused
    send_all_ctrl(
        stream,
        source_root,
        entries,
        chunk_size,
        progress,
        cancel,
        &pause_rx,
        1,
    )
    .await
}

/// Send all manifest entries with a bounded negotiated chunk window
/// (update plan §9.2). `window` = max in-flight chunks (1 = stop-and-wait).
#[allow(clippy::too_many_arguments)]
pub async fn send_all_ctrl<S, P>(
    stream: &mut S,
    source_root: &Path,
    entries: &[ManifestEntry],
    chunk_size: usize,
    progress: &Arc<P>,
    cancel: &watch::Receiver<bool>,
    pause: &watch::Receiver<bool>,
    window: usize,
) -> Result<(), PipelineError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    P: ProgressSink + 'static,
{
    let file_count = entries.iter().filter(|e| !e.is_dir).count();
    let bytes_total: u64 = entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
    write_frame(
        stream,
        &Frame::json(
            MsgType::ManifestBegin,
            &serde_json::json!({
                "wire_version": crate::protocol::WIRE_VERSION,
                "chunk_size": chunk_size,
                "window": window.max(1),
                "file_count": file_count,
                "bytes_total": bytes_total,
            }),
        )
        .map_err(|e| PipelineError::Protocol(e.to_string()))?,
    )
    .await?;
    // Every entry is announced as a ManifestEntry frame (directories first,
    // then files in manifest order); file payloads follow via send_file.
    for e in entries.iter().filter(|e| e.is_dir) {
        let f = Frame::json(MsgType::ManifestEntry, e)
            .map_err(|e| PipelineError::Protocol(e.to_string()))?;
        write_frame(stream, &f).await?;
    }
    for e in entries.iter().filter(|e| !e.is_dir) {
        wait_if_paused(pause, cancel).await?;
        if *cancel.borrow() {
            return Err(PipelineError::Canceled);
        }
        let f = Frame::json(MsgType::ManifestEntry, e)
            .map_err(|e| PipelineError::Protocol(e.to_string()))?;
        write_frame(stream, &f).await?;
        send_file(
            stream,
            source_root,
            e,
            chunk_size,
            progress,
            cancel,
            pause,
            window,
        )
        .await?;
    }
    let done = Frame::json(MsgType::ManifestEnd, &serde_json::json!({"ok": true}))
        .map_err(|e| PipelineError::Protocol(e.to_string()))?;
    write_frame(stream, &done).await?;
    Ok(())
}

/// Send one file. The receiver's FileBegin carries its resume offset and
/// the negotiated window (clamped by the receiver, update plan §9.2); the
/// sender seeks to the verified boundary and pipelines up to `window`
/// chunks in flight, awaiting acks FIFO. Every chunk is independently
/// digest-checked by the receiver before its ack.
#[allow(clippy::too_many_arguments)]
async fn send_file<S, P>(
    stream: &mut S,
    source_root: &Path,
    entry: &ManifestEntry,
    chunk_size: usize,
    progress: &Arc<P>,
    cancel: &watch::Receiver<bool>,
    pause: &watch::Receiver<bool>,
    window: usize,
) -> Result<(), PipelineError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    P: ProgressSink + 'static,
{
    let path = resolve_under_root(source_root, &entry.rel_path);
    let mut f = tokio::fs::File::open(&path)
        .await
        .map_err(|e| PipelineError::Protocol(format!("source open {}: {e}", path.display())))?;
    progress.file_started(entry);

    let window = window.max(1);
    write_frame(
        stream,
        &Frame::json(
            MsgType::FileBegin,
            &serde_json::json!({
                "file_id": entry.id,
                "size": entry.size,
                "blake3": entry.blake3,
                "window": window,
            }),
        )
        .map_err(|e| PipelineError::Protocol(e.to_string()))?,
    )
    .await?;

    // Receiver announces its staging state (resume offset) and its window.
    let rfb = await_ack(stream, cancel).await?;
    if rfb.kind != MsgType::FileBegin {
        return Err(PipelineError::Protocol(format!(
            "expected FileBegin, got {:?}",
            rfb.kind
        )));
    }
    let meta: serde_json::Value = serde_json::from_slice(&rfb.payload).unwrap_or_default();
    let resume_off: u64 = meta
        .get("resume_offset")
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    // Window negotiation: the receiver clamps our request; absent field
    // means an older receiver -> stop-and-wait (backward compatible).
    let effective_window: usize = meta
        .get("window")
        .and_then(|x| x.as_u64())
        .map(|w| (w as usize).min(window).max(1))
        .unwrap_or(1);

    let mut offset = resume_off.min(entry.size);
    f.seek(std::io::SeekFrom::Start(offset))
        .await
        .map_err(PipelineError::Io)?;

    // In-flight FIFO: offsets sent but not yet acked. Bounded by the
    // negotiated window; total in-flight memory <= window * chunk_size.
    let mut in_flight: std::collections::VecDeque<u64> = Default::default();
    let mut buf = vec![0u8; chunk_size.max(64 << 10)];

    // If the receiver already has the whole file (skip / conflict skip),
    // nothing to send; the commit exchange happens below.
    while offset < entry.size {
        wait_if_paused(pause, cancel).await?;
        if *cancel.borrow() {
            return Err(PipelineError::Canceled);
        }
        // Fill the window with chunks.
        while in_flight.len() < effective_window && offset < entry.size {
            let want = std::cmp::min(buf.len() as u64, entry.size - offset) as usize;
            let n = f.read(&mut buf[..want]).await.map_err(PipelineError::Io)?;
            if n == 0 {
                return Err(PipelineError::Io(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "source shortened during transfer",
                )));
            }
            let chunk_payload =
                encode_chunk(entry.id.parse::<u64>().unwrap_or(0), offset, &buf[..n]);
            write_frame(
                stream,
                &Frame {
                    kind: MsgType::ChunkData,
                    payload: chunk_payload,
                },
            )
            .await?;
            in_flight.push_back(offset);
            offset += n as u64;
        }
        // Await acks FIFO (receiver processes strictly in order).
        let ack = await_ack(stream, cancel).await?;
        match ack.kind {
            MsgType::ChunkAck => {
                let a: ChunkAck = ack
                    .json_as()
                    .map_err(|e| PipelineError::Protocol(e.to_string()))?;
                if !a.ok {
                    return Err(PipelineError::Protocol("receiver rejected chunk".into()));
                }
                let front = in_flight.pop_front().unwrap_or(a.offset);
                if a.offset != front {
                    return Err(PipelineError::Protocol(format!(
                        "ack out of order: expected {front}, got {}",
                        a.offset
                    )));
                }
                // Contiguous verified boundary: the next in-flight offset
                // (or the file end once everything is acked).
                let acked_to = in_flight.front().copied().unwrap_or(offset).min(entry.size);
                progress.file_progress(entry, acked_to);
            }
            MsgType::TransferCancel => return Err(PipelineError::Canceled),
            MsgType::Error => return Err(PipelineError::Protocol("receiver error".into())),
            other => {
                return Err(PipelineError::Protocol(format!(
                    "unexpected frame {:?}",
                    other
                )))
            }
        }
    }
    // Drain acks for the tail still in flight.
    while let Some(front) = in_flight.pop_front() {
        let ack = await_ack(stream, cancel).await?;
        match ack.kind {
            MsgType::ChunkAck => {
                let a: ChunkAck = ack
                    .json_as()
                    .map_err(|e| PipelineError::Protocol(e.to_string()))?;
                if !a.ok || a.offset != front {
                    return Err(PipelineError::Protocol("tail ack mismatch".into()));
                }
            }
            MsgType::TransferCancel => return Err(PipelineError::Canceled),
            other => {
                return Err(PipelineError::Protocol(format!(
                    "unexpected frame {:?} while draining",
                    other
                )))
            }
        }
    }
    progress.file_progress(entry, entry.size);

    write_frame(
        stream,
        &Frame::json(
            MsgType::FileCommit,
            &serde_json::json!({ "file_id": entry.id }),
        )
        .map_err(|e| PipelineError::Protocol(e.to_string()))?,
    )
    .await?;
    // Receiver answers commit with FileCommit ack (or FileAbort on error).
    let resp = await_ack(stream, cancel).await?;
    match resp.kind {
        MsgType::FileCommit => progress.file_done(entry, true),
        MsgType::FileAbort => return Err(PipelineError::DigestMismatch(entry.id.clone())),
        other => {
            return Err(PipelineError::Protocol(format!(
                "unexpected commit reply {:?}",
                other
            )))
        }
    }
    Ok(())
}

/// Receive a transfer: frame-driven receiver. Entries arrive as
/// ManifestEntry frames, are validated through the path-safety boundary,
/// and files stream chunk-by-chunk with verification, staging and atomic
/// commit. Journal-driven resume reuses prior verified offsets only after
/// revalidation. Supports windowed senders (chunks still arrive in order
/// over TLS/TCP) and honors pause by simply not reading (backpressure).
#[allow(clippy::too_many_arguments)]
pub async fn receive_all<S, P>(
    stream: &mut S,
    dest_root: &Path,
    journal_dir: &Path,
    header: JournalHeader,
    chunk_size: usize,
    progress: &Arc<P>,
    cancel: &watch::Receiver<bool>,
    pause: &watch::Receiver<bool>,
    begin: Option<serde_json::Value>,
    conflict_policy: &str,
    conflict: Option<Arc<crate::scheduler::ConflictGate>>,
) -> Result<(), PipelineError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    P: ProgressSink + 'static,
{
    let mut journal = Journal::open(journal_dir, &header.job_id)
        .map_err(|e| PipelineError::Protocol(format!("journal open: {e}")))?;
    let (hdr, resume) = journal
        .replay()
        .map_err(|e| PipelineError::Protocol(e.to_string()))?;
    if hdr.is_none() {
        journal
            .append(&JournalRecord::Header(header.clone()))
            .map_err(PipelineError::Io)?;
    }

    let mut sender_chunk = chunk_size;
    let mut seen_files = 0usize;
    let mut pending_begin = begin;
    let policy = parse_policy(conflict_policy);
    loop {
        if *cancel.borrow() {
            return Err(PipelineError::Canceled);
        }
        wait_if_paused(pause, cancel).await?;
        let f = match pending_begin.take() {
            Some(meta) => Frame {
                kind: MsgType::ManifestBegin,
                payload: serde_json::to_vec(&meta)
                    .map_err(|e| PipelineError::Protocol(e.to_string()))?,
            },
            None => read_frame(stream).await?,
        };
        match f.kind {
            MsgType::ManifestBegin => {
                let meta: serde_json::Value = serde_json::from_slice(&f.payload)
                    .map_err(|e| PipelineError::Protocol(e.to_string()))?;
                if let Some(cs) = meta.get("chunk_size").and_then(|v| v.as_u64()) {
                    sender_chunk = cs as usize;
                }
                // Cap the sender's chunk size by our own policy bound.
                sender_chunk = sender_chunk.clamp(64 << 10, 64 << 20);
            }
            MsgType::ManifestEntry => {
                let entry: ManifestEntry = serde_json::from_slice(&f.payload)
                    .map_err(|e| PipelineError::Protocol(e.to_string()))?;
                crate::pathcheck::validate_rel_path(&entry.rel_path)
                    .map_err(|e| PipelineError::Protocol(format!("manifest path rejected: {e}")))?;
                if entry.is_dir {
                    crate::store::prepare_dirs(dest_root, &entry.rel_path)
                        .map_err(|e| PipelineError::Protocol(e.to_string()))?;
                } else {
                    seen_files += 1;
                    receive_file(
                        stream,
                        dest_root,
                        &entry,
                        sender_chunk,
                        &mut journal,
                        &resume,
                        progress,
                        cancel,
                        pause,
                        policy,
                        conflict.clone(),
                    )
                    .await?;
                }
            }
            MsgType::ManifestEnd => break,
            MsgType::TransferCancel => return Err(PipelineError::Canceled),
            other => {
                return Err(PipelineError::Protocol(format!(
                    "unexpected frame {:?}",
                    other
                )))
            }
        }
    }
    journal.remove().map_err(PipelineError::Io)?;
    let _ = seen_files;
    Ok(())
}

fn parse_policy(s: &str) -> crate::store::ConflictPolicy {
    match s {
        "skip" => crate::store::ConflictPolicy::Skip,
        "rename" => crate::store::ConflictPolicy::Rename,
        // Fail closed: unknown policies ask the user (never silent overwrite).
        _ => crate::store::ConflictPolicy::Ask,
    }
}

/// Receive one file with the full conflict-policy flow (update plan §7.2:
/// never overwrite without explicit user consent; "ask" parks the job on
/// the conflict gate until the UI answers).
#[allow(clippy::too_many_arguments)]
async fn receive_file<S, P>(
    stream: &mut S,
    dest_root: &Path,
    entry: &ManifestEntry,
    chunk_size: usize,
    journal: &mut Journal,
    resume: &std::collections::HashMap<String, u64>,
    progress: &Arc<P>,
    cancel: &watch::Receiver<bool>,
    pause: &watch::Receiver<bool>,
    policy: crate::store::ConflictPolicy,
    conflict: Option<Arc<crate::scheduler::ConflictGate>>,
) -> Result<(), PipelineError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    P: ProgressSink + 'static,
{
    // Resolve the final destination (possibly renamed by a conflict answer).
    enum Plan {
        Transfer { final_path: PathBuf, replace: bool },
        Skip,
    }
    // The sender announces the file first; read that FileBegin before any
    // conflict decision so the frame order stays aligned (the skip path
    // answers with resume_offset=size right after this).
    let sender_fb = await_ack(stream, cancel).await?;
    if sender_fb.kind != MsgType::FileBegin {
        return Err(PipelineError::Protocol(format!(
            "expected FileBegin, got {:?}",
            sender_fb.kind
        )));
    }

    let final_path = resolve_under_root(dest_root, &entry.rel_path);
    let plan = match crate::store::conflict_decision(&final_path, policy) {
        Ok(crate::store::ConflictDecision::ProceedTemp(_)) => Plan::Transfer {
            final_path: final_path.clone(),
            replace: false,
        },
        Ok(crate::store::ConflictDecision::Skip) => Plan::Skip,
        Ok(crate::store::ConflictDecision::Rename(alt)) => Plan::Transfer {
            final_path: alt,
            replace: false,
        },
        Ok(crate::store::ConflictDecision::NeedUser) => {
            // Park the job on the conflict gate; the scheduler delivers the
            // UI answer. Cancellation wakes us via the gate.
            progress.conflict_parked(&entry.id, &final_path.display().to_string());
            let gate = conflict
                .clone()
                .ok_or_else(|| PipelineError::Protocol("no conflict gate available".into()))?;
            let answer = gate
                .ask(&entry.id, &final_path.display().to_string(), cancel)
                .await?;
            match answer.as_str() {
                "skip" => Plan::Skip,
                "rename" => {
                    let alt = crate::store::renamed_variant(&final_path);
                    Plan::Transfer {
                        final_path: alt,
                        replace: false,
                    }
                }
                "replace" => Plan::Transfer {
                    final_path: final_path.clone(),
                    replace: true,
                },
                other => {
                    return Err(PipelineError::Protocol(format!(
                        "invalid conflict answer {other:?}"
                    )))
                }
            }
        }
        Err(e) => return Err(PipelineError::Protocol(e.to_string())),
    };

    if let Plan::Skip = plan {
        skip_existing(stream, entry, progress, cancel).await?;
        return Ok(());
    }
    let (final_path, replace) = match plan {
        Plan::Transfer {
            final_path,
            replace,
        } => (final_path, replace),
        Plan::Skip => unreachable!(),
    };

    let temp = crate::store::temp_path(&final_path);
    let verified = resume.get(&entry.id).copied().unwrap_or(0);
    if !validate_staged(&temp, verified).map_err(|e| PipelineError::Protocol(e.to_string()))? {
        // Staged data invalid or missing: restart this file from zero.
        let _ = tokio::fs::remove_file(&temp).await;
        journal
            .append(&JournalRecord::Progress(JournalProgress {
                file_id: entry.id.clone(),
                verified_offset: 0,
            }))
            .map_err(PipelineError::Io)?;
    }

    let mut staging = StagingFile::open(temp, final_path.clone())
        .map_err(|e| PipelineError::Protocol(format!("staging open: {e}")))?;
    let mut offset = verified.min(entry.size);
    let mut hasher = blake3::Hasher::new();
    if offset > 0 {
        // Re-hash the durable prefix (resume revalidation, brief §17.5).
        let mut prefix = tokio::fs::File::open(staging.path()).await.map_err(|e| {
            PipelineError::Protocol(format!("rehash open {}: {e}", staging.path().display()))
        })?;
        let mut buf = vec![0u8; chunk_size.max(64 << 10)];
        let mut left = offset;
        while left > 0 {
            let want = std::cmp::min(buf.len() as u64, left) as usize;
            let n = prefix
                .read(&mut buf[..want])
                .await
                .map_err(PipelineError::Io)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            left -= n as u64;
        }
    }
    progress.file_started(entry);

    // Tell the sender where to resume and how many chunks may be in flight.
    write_frame(
        stream,
        &Frame::json(
            MsgType::FileBegin,
            &serde_json::json!({
                "file_id": entry.id,
                "size": entry.size,
                "resume_offset": offset,
                "window": crate::session::RECEIVER_WINDOW_MAX,
            }),
        )
        .map_err(|e| PipelineError::Protocol(e.to_string()))?,
    )
    .await?;

    loop {
        if *cancel.borrow() {
            // Checkpoint state; staging + journal remain for later resume.
            return Err(PipelineError::Canceled);
        }
        wait_if_paused(pause, cancel).await?;
        let f = read_frame(stream).await?;
        match f.kind {
            MsgType::ChunkData => {
                let chunk =
                    decode_chunk(&f.payload).map_err(|e| PipelineError::Protocol(e.to_string()))?;
                let cfile = entry.id.parse::<u64>().unwrap_or(0);
                if chunk.file_id != cfile || chunk.offset != offset {
                    write_frame(
                        stream,
                        &Frame::json(
                            MsgType::Error,
                            &serde_json::json!({
                                "code": "chunk_order", "file_id": entry.id,
                            }),
                        )
                        .map_err(|e| PipelineError::Protocol(e.to_string()))?,
                    )
                    .await?;
                    return Err(PipelineError::Protocol("chunk offset/file mismatch".into()));
                }
                hasher.update(&chunk.data);
                staging.write_at(offset, &chunk.data).map_err(|e| {
                    PipelineError::Protocol(format!("staging write @{}: {e}", offset))
                })?;
                offset += chunk.data.len() as u64;
                write_frame(
                    stream,
                    &Frame::json(
                        MsgType::ChunkAck,
                        &ChunkAck {
                            file_id: cfile,
                            offset: chunk.offset,
                            ok: true,
                        },
                    )
                    .map_err(|e| PipelineError::Protocol(e.to_string()))?,
                )
                .await?;
                progress.file_progress(entry, offset);
            }
            MsgType::FileCommit => break,
            MsgType::TransferCancel => return Err(PipelineError::Canceled),
            other => {
                return Err(PipelineError::Protocol(format!(
                    "unexpected frame {:?}",
                    other
                )))
            }
        }
        // Checkpoint cadence: every chunk for small files (so short files
        // still resume at a verified boundary), otherwise every 8 chunks.
        let cs = chunk_size.max(1) as u64;
        let every: u64 = if entry.size <= cs * 8 { 1 } else { 8 };
        if offset > 0 && (offset / cs) % every == 0 {
            journal
                .append(&JournalRecord::Progress(JournalProgress {
                    file_id: entry.id.clone(),
                    verified_offset: offset,
                }))
                .map_err(PipelineError::Io)?;
        }
    }

    // Final verification: full-file digest must match the manifest entry.
    let got = hasher.finalize().to_hex().to_string();
    if got != entry.blake3 {
        let _ = staging.quarantine();
        write_frame(
            stream,
            &Frame::json(
                MsgType::FileAbort,
                &serde_json::json!({
                    "file_id": entry.id, "code": "digest_mismatch",
                }),
            )
            .map_err(|e| PipelineError::Protocol(e.to_string()))?,
        )
        .await?;
        return Err(PipelineError::DigestMismatch(entry.id.clone()));
    }
    staging
        .flush_durable()
        .map_err(|e| PipelineError::Protocol(format!("flush: {e}")))?;
    if replace {
        // Explicit user-consented replacement: the only path that removes
        // an existing destination file (update plan §7.2).
        let _ = std::fs::remove_file(&final_path);
    }
    staging
        .commit()
        .map_err(|e| PipelineError::Protocol(format!("commit {}: {e}", "rename")))?;
    write_frame(
        stream,
        &Frame::json(
            MsgType::FileCommit,
            &serde_json::json!({"file_id": entry.id}),
        )
        .map_err(|e| PipelineError::Protocol(e.to_string()))?,
    )
    .await?;
    journal
        .append(&JournalRecord::Progress(JournalProgress {
            file_id: entry.id.clone(),
            verified_offset: entry.size,
        }))
        .map_err(PipelineError::Io)?;
    progress.file_done(entry, true);
    Ok(())
}

/// Existing skip flow: the sender is told to resume at EOF so no data
/// flows, and the commit exchange completes normally. Still participates
/// in the protocol.
async fn skip_existing<S, P>(
    stream: &mut S,
    entry: &ManifestEntry,
    progress: &Arc<P>,
    cancel: &watch::Receiver<bool>,
) -> Result<(), PipelineError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    P: ProgressSink + 'static,
{
    write_frame(
        stream,
        &Frame::json(
            MsgType::FileBegin,
            &serde_json::json!({
                "file_id": entry.id, "size": entry.size, "resume_offset": entry.size,
            }),
        )
        .map_err(|e| PipelineError::Protocol(e.to_string()))?,
    )
    .await?;
    // Sender skips chunks and sends FileCommit immediately.
    let mut resp = await_ack(stream, cancel).await?;
    if resp.kind == MsgType::ChunkData {
        // Defensive: drain any chunk already in flight, ack it, then
        // expect the commit. Bounded drain (one chunk max).
        write_frame(
            stream,
            &Frame::json(
                MsgType::ChunkAck,
                &ChunkAck {
                    file_id: entry.id.parse::<u64>().unwrap_or(0),
                    offset: 0,
                    ok: true,
                },
            )
            .map_err(|e| PipelineError::Protocol(e.to_string()))?,
        )
        .await?;
        resp = await_ack(stream, cancel).await?;
    }
    if resp.kind != MsgType::FileCommit {
        return Err(PipelineError::Protocol(format!(
            "expected FileCommit, got {:?}",
            resp.kind
        )));
    }
    write_frame(
        stream,
        &Frame::json(
            MsgType::FileCommit,
            &serde_json::json!({"file_id": entry.id}),
        )
        .map_err(|e| PipelineError::Protocol(e.to_string()))?,
    )
    .await?;
    progress.file_done(entry, false);
    Ok(())
}

/// No-op progress sink for tests and benchmarks.
pub struct NullProgress;
impl ProgressSink for NullProgress {}
