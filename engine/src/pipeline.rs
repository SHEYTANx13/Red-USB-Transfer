//! Sender/receiver transfer pipelines (brief §5, §17.5): sequential
//! per-file streaming with per-chunk BLAKE3 verification, bounded staging,
//! durable commit, journal-driven resume. Concurrency defaults are
//! deliberately conservative; tuning happens only with hardware benchmark
//! evidence (§17.6).

use std::path::Path;
use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite};

use crate::journal::{Journal, JournalHeader, JournalProgress, JournalRecord};
use crate::pathcheck::{resolve_under_root, ManifestEntry};
use crate::protocol::{
    decode_chunk, encode_chunk, read_frame, write_frame, ChunkAck, Frame, MsgType,
};
use crate::store::{validate_staged, StagingFile};

impl From<crate::protocol::FrameError> for PipelineError {
    fn from(e: crate::protocol::FrameError) -> Self {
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
}

/// Send all manifest entries over a framed TLS stream. `resume_offsets`
/// skip already-verified prefixes (receiver revalidated them beforehand).
pub async fn send_all<S, P>(
    stream: &mut S,
    source_root: &Path,
    entries: &[ManifestEntry],
    chunk_size: usize,
    progress: &Arc<P>,
    cancel: &tokio::sync::watch::Receiver<bool>,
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
        if *cancel.borrow() {
            return Err(PipelineError::Canceled);
        }
        let f = Frame::json(MsgType::ManifestEntry, e)
            .map_err(|e| PipelineError::Protocol(e.to_string()))?;
        write_frame(stream, &f).await?;
        send_file(stream, source_root, e, chunk_size, progress, cancel).await?;
    }
    let done = Frame::json(MsgType::ManifestEnd, &serde_json::json!({"ok": true}))
        .map_err(|e| PipelineError::Protocol(e.to_string()))?;
    write_frame(stream, &done).await?;
    Ok(())
}

/// Send one file. The receiver's FileBegin carries its resume offset; the
/// sender seeks there, so an interrupted file continues at the verified
/// boundary.
async fn send_file<S, P>(
    stream: &mut S,
    source_root: &Path,
    entry: &ManifestEntry,
    chunk_size: usize,
    progress: &Arc<P>,
    cancel: &tokio::sync::watch::Receiver<bool>,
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

    write_frame(
        stream,
        &Frame::json(
            MsgType::FileBegin,
            &serde_json::json!({
                "file_id": entry.id,
                "size": entry.size,
                "blake3": entry.blake3,
            }),
        )
        .map_err(|e| PipelineError::Protocol(e.to_string()))?,
    )
    .await?;

    // Receiver announces its staging state (resume offset).
    let rfb = read_frame(stream).await?;
    if rfb.kind != MsgType::FileBegin {
        return Err(PipelineError::Protocol(format!(
            "expected FileBegin, got {:?}",
            rfb.kind
        )));
    }
    let resume_off: u64 = serde_json::from_slice::<serde_json::Value>(&rfb.payload)
        .ok()
        .and_then(|v| v.get("resume_offset").and_then(|x| x.as_u64()))
        .unwrap_or(0);
    let mut offset = resume_off.min(entry.size);
    f.seek(std::io::SeekFrom::Start(offset))
        .await
        .map_err(PipelineError::Io)?;

    let mut buf = vec![0u8; chunk_size.max(64 << 10)];
    while offset < entry.size {
        if *cancel.borrow() {
            return Err(PipelineError::Canceled);
        }
        let want = std::cmp::min(buf.len() as u64, entry.size - offset) as usize;
        let n = f.read(&mut buf[..want]).await.map_err(PipelineError::Io)?;
        if n == 0 {
            return Err(PipelineError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "source shortened during transfer",
            )));
        }
        let chunk_payload = encode_chunk(entry.id.parse::<u64>().unwrap_or(0), offset, &buf[..n]);
        write_frame(
            stream,
            &Frame {
                kind: MsgType::ChunkData,
                payload: chunk_payload,
            },
        )
        .await?;
        // Await the idempotent ack (window of 1: sequential, conservative).
        let ack = read_frame(stream).await?;
        match ack.kind {
            MsgType::ChunkAck => {
                let a: ChunkAck = ack
                    .json_as()
                    .map_err(|e| PipelineError::Protocol(e.to_string()))?;
                if !a.ok {
                    return Err(PipelineError::Protocol("receiver rejected chunk".into()));
                }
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
        offset += n as u64;
        progress.file_progress(entry, offset);
    }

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
    let resp = read_frame(stream).await?;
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
/// revalidation.
#[allow(clippy::too_many_arguments)]
pub async fn receive_all<S, P>(
    stream: &mut S,
    dest_root: &Path,
    journal_dir: &Path,
    header: JournalHeader,
    chunk_size: usize,
    progress: &Arc<P>,
    cancel: &tokio::sync::watch::Receiver<bool>,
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
    loop {
        if *cancel.borrow() {
            return Err(PipelineError::Canceled);
        }
        let f = read_frame(stream).await?;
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

#[allow(clippy::too_many_arguments)]
async fn receive_file<S, P>(
    stream: &mut S,
    dest_root: &Path,
    entry: &ManifestEntry,
    chunk_size: usize,
    journal: &mut Journal,
    resume: &std::collections::HashMap<String, u64>,
    progress: &Arc<P>,
    cancel: &tokio::sync::watch::Receiver<bool>,
) -> Result<(), PipelineError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    P: ProgressSink + 'static,
{
    let final_path = resolve_under_root(dest_root, &entry.rel_path);
    if let Some(parent) = final_path.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(|e| {
            PipelineError::Protocol(format!("create_dir_all {}: {e}", parent.display()))
        })?;
    }

    // Sender announces the file; our reply carries the resume offset.
    let sender_fb = read_frame(stream).await?;
    if sender_fb.kind != MsgType::FileBegin {
        return Err(PipelineError::Protocol(format!(
            "expected FileBegin, got {:?}",
            sender_fb.kind
        )));
    }

    // Conflict policy (MVP default: skip-existing; ask/replace flows through
    // the UI via job_conflict events in the control plane). Skipping still
    // participates in the protocol: the sender is told to resume at EOF so
    // no data flows, and the commit exchange completes normally.
    if final_path.exists() {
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
        let mut resp = read_frame(stream).await?;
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
            resp = read_frame(stream).await?;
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
        return Ok(());
    }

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

    let mut staging = StagingFile::open(temp, final_path)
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

    // Tell the sender where to resume.
    write_frame(
        stream,
        &Frame::json(
            MsgType::FileBegin,
            &serde_json::json!({
                "file_id": entry.id,
                "size": entry.size,
                "resume_offset": offset,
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

/// No-op progress sink for tests and benchmarks.
pub struct NullProgress;
impl ProgressSink for NullProgress {}
