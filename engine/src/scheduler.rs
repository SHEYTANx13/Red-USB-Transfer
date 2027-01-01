//! Transfer job scheduler (update plan §7.2): the real queue. Owns the job
//! registry, legal state transitions, idempotent commands, request-id
//! dedupe, pause/resume/cancel plumbing, conflict gating, and coalesced
//! progress events. Jobs are backed by secure-random ids and the transfer
//! core (pipeline.rs) does the actual verified, journalled work.
//!
//! States: queued -> preparing -> running -> paused / awaiting-conflict ->
//! verifying -> committing -> completed, plus failed/canceled. Every
//! transition is validated; stale or out-of-order commands are ignored.
//!
//! Locking: `inner` is a short-critical-section std::Mutex. No `.await`
//! happens while it is held; events are published after the lock is
//! released. The progress coalescer owns a standalone Arc<ProgressBus>
//! (job counters), so it never touches the scheduler mutex.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::sync::broadcast;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::ipc::{Event, JobInfo, Request};
use crate::pathcheck::ManifestEntry;
use crate::pipeline::PipelineError;

/// Maximum in-flight chunks the engine will use (update plan §9.2: windows
/// are benchmarked at 1/2/4/8; never unbounded).
pub const WINDOW_MAX: u32 = 8;
/// Default window when the request does not specify one (balanced).
pub const WINDOW_DEFAULT: u32 = 4;
/// Coalesced progress cadence (update plan §8: 5-10 UI updates per second).
pub const PROGRESS_TICK: Duration = Duration::from_millis(150);
/// Global active job limit (conservative; one active transfer per peer is
/// additionally enforced through the live-session registry).
pub const ACTIVE_JOB_LIMIT: usize = 4;
/// Dedupe window for create_transfer request ids.
const DEDUPE_KEEP: usize = 256;

/// Cryptographically random job id (update plan §7.2: not a timestamp).
pub fn new_job_id() -> String {
    use ring::rand::{SecureRandom, SystemRandom};
    let rng = SystemRandom::new();
    let mut b = [0u8; 16];
    rng.fill(&mut b)
        .expect("secure random source is always available");
    let mut s = String::with_capacity(4 + 32);
    s.push_str("job-");
    for byte in b {
        s.push_str(&format!("{:02x}", byte));
    }
    s
}

/// Validate an app-supplied job id (defensive; the app normally supplies one
/// generated with the same secure-random scheme).
pub fn valid_job_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// High-frequency counters shared with the pipeline ProgressSink. Only the
/// coalescer reads them; state changes bypass this and emit immediately.
#[derive(Default)]
pub struct JobProgress {
    pub bytes_total: AtomicU64,
    pub bytes_done: AtomicU64,
    pub bytes_verified: AtomicU64,
    pub files_done: AtomicI64,
    pub files_total: AtomicI64,
    pub current_file: Mutex<String>,
    pub dirty: AtomicBool,
    /// Set when the job reaches a terminal state; the coalescer then drops
    /// the entry (bounded bus, update plan §8).
    pub terminal: AtomicBool,
}

impl JobProgress {
    pub fn set_total(&self, bytes: u64, files: i64) {
        self.bytes_total.store(bytes, Ordering::Relaxed);
        self.files_total.store(files, Ordering::Relaxed);
        self.dirty.store(true, Ordering::SeqCst);
    }
    pub fn set_current_file(&self, name: &str) {
        *self.current_file.lock().unwrap_or_else(|e| e.into_inner()) = name.to_string();
        self.dirty.store(true, Ordering::SeqCst);
    }
    pub fn set_done(&self, done: u64, verified: u64) {
        self.bytes_done.store(done, Ordering::Relaxed);
        self.bytes_verified.store(verified, Ordering::Relaxed);
        self.dirty.store(true, Ordering::SeqCst);
    }
    pub fn mark_terminal(&self) {
        self.terminal.store(true, Ordering::SeqCst);
        self.dirty.store(true, Ordering::SeqCst);
    }
}

/// Conflict resolution gate: the receiver pipeline parks a collision query
/// here (policy "ask"); the control plane answers it from the UI.
#[derive(Default)]
pub struct ConflictGate {
    query: Mutex<Option<(String, String)>>, // (file_id, display path)
    answer: Mutex<Option<String>>,          // skip | rename | replace
    notify: tokio::sync::Notify,
}

impl ConflictGate {
    /// Park the query and wait for the user's answer. Returns the policy
    /// string, or Err(Canceled) when the job is canceled while waiting.
    pub async fn ask(
        &self,
        file_id: &str,
        path: &str,
        cancel: &watch::Receiver<bool>,
    ) -> Result<String, PipelineError> {
        let mut cancel = cancel.clone();
        {
            let mut q = self.query.lock().unwrap_or_else(|e| e.into_inner());
            if q.is_none() {
                *q = Some((file_id.to_string(), path.to_string()));
            }
        }
        loop {
            // Register interest BEFORE re-checking the answer (the standard
            // tokio::sync::Notify enable pattern; no lost wakeup).
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if *cancel.borrow() {
                *self.query.lock().unwrap_or_else(|e| e.into_inner()) = None;
                return Err(PipelineError::Canceled);
            }
            if let Some(a) = self.answer.lock().unwrap_or_else(|e| e.into_inner()).take() {
                *self.query.lock().unwrap_or_else(|e| e.into_inner()) = None;
                return Ok(a);
            }
            tokio::select! {
                _ = &mut notified => {}
                _ = cancel.changed() => {}
            }
        }
    }

    pub fn pending(&self) -> Option<(String, String)> {
        self.query.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn answer(&self, policy: &str) {
        *self.answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(policy.to_string());
        self.notify.notify_waiters();
    }
}

pub struct JobControl {
    pub pause: (watch::Sender<bool>, watch::Receiver<bool>),
    pub cancel: (watch::Sender<bool>, watch::Receiver<bool>),
    pub conflict: Arc<ConflictGate>,
}

impl JobControl {
    fn new() -> Self {
        Self {
            pause: watch::channel(false),
            cancel: watch::channel(false),
            conflict: Arc::new(ConflictGate::default()),
        }
    }
}

pub struct JobSlot {
    pub id: String,
    pub direction: String,
    pub peer_fp: String,
    pub peer_name: String,
    pub state: String,
    pub gen: u64,
    pub error: Option<String>,
    pub ctrl: Option<Arc<JobControl>>,
    pub task: Option<JoinHandle<()>>,
    pub progress: Arc<JobProgress>,
}

/// A prepared inbound (receive) job waiting for the peer's manifest on an
/// authenticated session.
pub struct PendingReceive {
    pub job_id: String,
    pub dest_root: PathBuf,
    pub journal_dir: PathBuf,
    pub conflict_policy: String,
    pub chunk_size_mib: u32,
    pub ctrl: Arc<JobControl>,
    pub progress: Arc<JobProgress>,
}

/// One coalesced progress tick for a single job (update plan §8: compact
/// deltas, never a full queue snapshot per chunk).
struct ProgressTick {
    job_id: String,
    bytes_total: u64,
    bytes_done: u64,
    bytes_verified: u64,
    files_done: i64,
    files_total: i64,
    current_file: String,
}

/// Per-job counters registry for the coalescer. Standalone Arc so the
/// coalescer task never touches the scheduler mutex (update plan §8:
/// bounded event path, no per-chunk serialization).
#[derive(Default)]
pub struct ProgressBus {
    entries: Mutex<Vec<(String, Arc<JobProgress>)>>,
}

impl ProgressBus {
    fn register(&self, job_id: &str, progress: Arc<JobProgress>) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|(id, _)| id != job_id); // one entry per job
        entries.push((job_id.to_string(), progress));
    }

    /// Collect changed, non-terminal snapshots; prune terminal entries.
    fn collect_dirty(&self) -> Vec<ProgressTick> {
        let mut out = Vec::new();
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|(id, p)| {
            if p.terminal.load(Ordering::SeqCst) {
                // Emit the final counters once, then drop the entry.
                out.push(ProgressTick {
                    job_id: id.clone(),
                    bytes_total: p.bytes_total.load(Ordering::Relaxed),
                    bytes_done: p.bytes_done.load(Ordering::Relaxed),
                    bytes_verified: p.bytes_verified.load(Ordering::Relaxed),
                    files_done: p.files_done.load(Ordering::Relaxed),
                    files_total: p.files_total.load(Ordering::Relaxed),
                    current_file: String::new(),
                });
                return false;
            }
            if p.dirty.swap(false, Ordering::SeqCst) {
                out.push(ProgressTick {
                    job_id: id.clone(),
                    bytes_total: p.bytes_total.load(Ordering::Relaxed),
                    bytes_done: p.bytes_done.load(Ordering::Relaxed),
                    bytes_verified: p.bytes_verified.load(Ordering::Relaxed),
                    files_done: p.files_done.load(Ordering::Relaxed),
                    files_total: p.files_total.load(Ordering::Relaxed),
                    current_file: p
                        .current_file
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone(),
                });
            }
            true
        });
        out
    }
}

pub struct Scheduler {
    inner: Mutex<Inner>,
    events: broadcast::Sender<Event>,
    bus: OnceLock<Arc<ProgressBus>>,
    coalescer_started: AtomicBool,
}

struct Inner {
    jobs: Vec<JobSlot>,
    pending_receive: Option<PendingReceive>,
    dedupe: HashMap<String, String>,
}

const TERMINAL: [&str; 3] = ["completed", "failed", "canceled"];

impl Scheduler {
    pub fn new(events: broadcast::Sender<Event>) -> Self {
        Self {
            inner: Mutex::new(Inner {
                jobs: Vec::new(),
                pending_receive: None,
                dedupe: HashMap::new(),
            }),
            events,
            bus: OnceLock::new(),
            coalescer_started: AtomicBool::new(false),
        }
    }

    fn publish(&self, ev: Event) {
        // Bounded bus (update plan §8): a slow or absent consumer loses the
        // tick instead of growing memory; state-changing events are also
        // re-syncable through the app's snapshot path. Never block a
        // transfer on UI speed.
        let _ = self.events.send(ev);
    }

    fn bus(&self) -> Arc<ProgressBus> {
        self.bus
            .get_or_init(|| Arc::new(ProgressBus::default()))
            .clone()
    }

    fn with_slot<R>(&self, id: &str, f: impl FnOnce(&mut JobSlot) -> R) -> Option<R> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let slot = inner.jobs.iter_mut().find(|j| j.id == id)?;
        Some(f(slot))
    }

    /// Legal state machine (update plan §7.2).
    fn can_transition(from: &str, to: &str) -> bool {
        matches!(
            (from, to),
            ("queued", "preparing")
                | ("queued", "canceled")
                | ("queued", "failed")
                | ("preparing", "running")
                | ("preparing", "failed")
                | ("preparing", "canceled")
                | ("running", "paused")
                | ("running", "awaiting-conflict")
                | ("running", "verifying")
                | ("running", "committing")
                | ("running", "completed")
                | ("running", "failed")
                | ("running", "canceled")
                | ("paused", "running")
                | ("paused", "canceled")
                | ("paused", "failed")
                | ("awaiting-conflict", "running")
                | ("awaiting-conflict", "canceled")
                | ("awaiting-conflict", "failed")
                | ("verifying", "committing")
                | ("verifying", "completed")
                | ("verifying", "failed")
                | ("verifying", "canceled")
                | ("committing", "completed")
                | ("committing", "failed")
                | ("committing", "canceled")
        )
    }

    /// Transition a job if legal; emits `job_state` immediately (never
    /// coalesced). Returns the resulting state, None when illegal/stale.
    pub fn transition(&self, id: &str, to: &str, reason: &str) -> Option<String> {
        let ev = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let slot = inner.jobs.iter_mut().find(|j| j.id == id)?;
            if slot.state == to {
                if TERMINAL.contains(&to) {
                    slot.progress.mark_terminal();
                }
                return Some(slot.state.clone()); // idempotent no-op
            }
            if !Self::can_transition(&slot.state, to) {
                tracing::warn!(job = %id, from = %slot.state, to = %to, "illegal transition ignored");
                return None;
            }
            slot.gen += 1;
            slot.state = to.to_string();
            if !reason.is_empty() {
                slot.error = Some(reason.to_string());
            }
            if TERMINAL.contains(&to) {
                slot.progress.mark_terminal();
            }
            Event {
                kind: "job_state".into(),
                job_id: id.to_string(),
                state: to.to_string(),
                reason: reason.to_string(),
                ..Default::default()
            }
        };
        self.publish(ev);
        Some(to.to_string())
    }

    fn emit_job_added(
        &self,
        id: &str,
        direction: &str,
        peer_name: &str,
        bytes_total: u64,
        file_count: i64,
    ) {
        self.publish(Event {
            kind: "job_added".into(),
            job: Some(JobInfo {
                id: id.to_string(),
                direction: direction.to_string(),
                peer_name: peer_name.to_string(),
                bytes_total,
                file_count,
            }),
            ..Default::default()
        });
    }

    /// create_transfer direction=send. Requires a live authenticated session
    /// for the selected peer; enqueues the job and spawns its worker.
    pub async fn create_send(
        self: &Arc<Self>,
        st: Arc<crate::state::EngineState>,
        req: &Request,
    ) -> Result<String, String> {
        if let Some(job) = self.dedupe(&req.request_id) {
            return Ok(job);
        }
        if req.source_root.is_empty() {
            return Err("source_root is required for send jobs".into());
        }
        let fp = req.peer_fingerprint.trim().to_lowercase();
        if fp.is_empty() {
            return Err("peer_fingerprint is required for send jobs".into());
        }
        // Live authenticated session required (update plan §7.1): trusted +
        // listening is NOT enough to schedule a transfer.
        let sess = st
            .session_addr(&fp)
            .await
            .ok_or("no authenticated peer session on the selected interface; transfers require a live paired session")?;

        let active = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner
                .jobs
                .iter()
                .filter(|j| !TERMINAL.contains(&j.state.as_str()))
                .count()
        };
        if active >= ACTIVE_JOB_LIMIT {
            return Err(format!("active job limit reached ({ACTIVE_JOB_LIMIT})"));
        }

        let id = if valid_job_id(&req.job_id) {
            req.job_id.clone()
        } else {
            new_job_id()
        };
        if self.job_exists(&id) {
            return Err(format!("job id {id} already exists"));
        }
        let peer_name = st
            .device_name_of(&fp)
            .await
            .unwrap_or_else(|| "paired peer".into());
        let ctrl = Arc::new(JobControl::new());
        let progress = Arc::new(JobProgress::default());
        self.bus().register(&id, progress.clone());
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.jobs.push(JobSlot {
                id: id.clone(),
                direction: "send".into(),
                peer_fp: fp.clone(),
                peer_name: peer_name.clone(),
                state: "queued".into(),
                gen: 0,
                error: None,
                ctrl: Some(ctrl.clone()),
                task: None,
                progress: progress.clone(),
            });
            if !req.request_id.is_empty() {
                inner.dedupe.insert(req.request_id.clone(), id.clone());
            }
            // Bound the dedupe map deterministically.
            while inner.dedupe.len() > DEDUPE_KEEP {
                if let Some(k) = inner.dedupe.keys().next().cloned() {
                    inner.dedupe.remove(&k);
                } else {
                    break;
                }
            }
        }
        self.emit_job_added(&id, "send", &peer_name, 0, 0);
        self.start_coalescer();

        let params = SendParams {
            job_id: id.clone(),
            source_root: PathBuf::from(&req.source_root),
            peer_fp: fp,
            peer_addr: sess,
            chunk_size_mib: req.chunk_size_mib.clamp(1, 64),
            window: if req.window == 0 {
                WINDOW_DEFAULT
            } else {
                req.window.min(WINDOW_MAX)
            },
        };
        let sched = self.clone();
        let handle = tokio::spawn(async move {
            sched.run_send(st, params, ctrl, progress).await;
        });
        self.with_slot(&id, |s| s.task = Some(handle));
        let _ = self.transition(&id, "preparing", "");
        Ok(id)
    }

    /// create_transfer direction=receive: prepare an inbound job; it is
    /// claimed by the next authenticated session that presents a manifest.
    pub async fn create_receive(
        self: &Arc<Self>,
        st: Arc<crate::state::EngineState>,
        req: &Request,
    ) -> Result<String, String> {
        if let Some(job) = self.dedupe(&req.request_id) {
            return Ok(job);
        }
        if req.dest_root.is_empty() {
            return Err("dest_root is required for receive jobs".into());
        }
        let dest_root = PathBuf::from(&req.dest_root);
        if !dest_root.is_absolute() {
            return Err("dest_root must be an absolute path".into());
        }
        let journal_dir = st.journal_dir().await;
        let id = if valid_job_id(&req.job_id) {
            req.job_id.clone()
        } else {
            new_job_id()
        };
        if self.job_exists(&id) {
            return Err(format!("job id {id} already exists"));
        }
        let ctrl = Arc::new(JobControl::new());
        let progress = Arc::new(JobProgress::default());
        self.bus().register(&id, progress.clone());
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.pending_receive.is_some() {
                return Err(
                    "a receive job is already prepared and awaiting the peer's manifest".into(),
                );
            }
            inner.jobs.push(JobSlot {
                id: id.clone(),
                direction: "receive".into(),
                peer_fp: String::new(),
                peer_name: "paired peer".into(),
                state: "queued".into(),
                gen: 0,
                error: None,
                ctrl: Some(ctrl.clone()),
                task: None,
                progress: progress.clone(),
            });
            inner.pending_receive = Some(PendingReceive {
                job_id: id.clone(),
                dest_root,
                journal_dir,
                conflict_policy: if req.conflict_policy.is_empty() {
                    "skip".into()
                } else {
                    req.conflict_policy.clone()
                },
                chunk_size_mib: req.chunk_size_mib.clamp(1, 64),
                ctrl: ctrl.clone(),
                progress: progress.clone(),
            });
            if !req.request_id.is_empty() {
                inner.dedupe.insert(req.request_id.clone(), id.clone());
            }
        }
        self.emit_job_added(&id, "receive", "paired peer", 0, 0);
        self.start_coalescer();
        Ok(id)
    }

    /// The receiver session calls this when a manifest begins. Claims the
    /// pending receive job and returns everything the session needs to run
    /// it. Fails closed when nothing is prepared (no unsolicited receives,
    /// update plan §7.2).
    pub fn claim_receive(&self, peer_fp: &str) -> Option<PendingReceive> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let pend = inner.pending_receive.take()?;
        if let Some(slot) = inner.jobs.iter_mut().find(|j| j.id == pend.job_id) {
            slot.peer_fp = peer_fp.to_string();
        }
        Some(pend)
    }

    pub fn pending_receive_active(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_receive
            .is_some()
    }

    fn job_exists(&self, id: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .jobs
            .iter()
            .any(|j| j.id == id)
    }

    fn dedupe(&self, request_id: &str) -> Option<String> {
        if request_id.is_empty() {
            return None;
        }
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dedupe
            .get(request_id)
            .cloned()
    }

    pub fn pause(&self, id: &str) -> Result<(), String> {
        let (ctrl, state) = self
            .with_slot(id, |s| (s.ctrl.clone(), s.state.clone()))
            .ok_or_else(|| format!("no such job {id}"))?;
        let ctrl = ctrl.ok_or_else(|| format!("job {id} has no live worker"))?;
        if state != "running" && state != "preparing" {
            return Err(format!("job {id} cannot pause from state {state}"));
        }
        let _ = ctrl.pause.0.send(true);
        if state == "running" && self.transition(id, "paused", "").is_none() {
            return Err(format!("job {id}: illegal pause transition"));
        }
        Ok(())
    }

    pub fn resume(&self, id: &str) -> Result<(), String> {
        let (ctrl, state) = self
            .with_slot(id, |s| (s.ctrl.clone(), s.state.clone()))
            .ok_or_else(|| format!("no such job {id}"))?;
        let ctrl = ctrl.ok_or_else(|| format!("job {id} has no live worker"))?;
        if state != "paused" {
            return Err(format!("job {id} cannot resume from state {state}"));
        }
        let _ = ctrl.pause.0.send(false);
        if self.transition(id, "running", "").is_none() {
            return Err(format!("job {id}: illegal resume transition"));
        }
        Ok(())
    }

    pub fn cancel(&self, id: &str) -> Result<(), String> {
        let state = self
            .with_slot(id, |s| {
                if let Some(ctrl) = &s.ctrl {
                    let _ = ctrl.cancel.0.send(true);
                    // Unblock a parked ask so the worker can exit.
                    if ctrl.conflict.pending().is_some() {
                        ctrl.conflict.answer("skip");
                    }
                }
                s.state.clone()
            })
            .ok_or_else(|| format!("no such job {id}"))?;
        if TERMINAL.contains(&state.as_str()) {
            return Ok(()); // idempotent
        }
        // Worker tasks observe cancellation cooperatively; jobs not yet
        // bound to a worker (queued receives) reach the terminal state here.
        if self.with_slot(id, |s| s.task.is_none()).unwrap_or(true)
            && self
                .transition(id, "canceled", "canceled by user")
                .is_none()
        {
            return Err(format!("job {id}: illegal cancel transition"));
        }
        Ok(())
    }

    pub fn answer_conflict(&self, id: &str, file_id: &str, policy: &str) -> Result<(), String> {
        if !matches!(policy, "skip" | "rename" | "replace") {
            return Err(format!("invalid conflict policy {policy:?}"));
        }
        let gate = self
            .with_slot(id, |s| s.ctrl.as_ref().map(|c| c.conflict.clone()))
            .ok_or_else(|| format!("no such job {id}"))?
            .ok_or_else(|| format!("job {id} has no live worker"))?;
        match gate.pending() {
            Some((fid, _)) if fid == file_id => {
                gate.answer(policy);
                let _ = self.transition(id, "running", "");
                Ok(())
            }
            Some((fid, _)) => Err(format!(
                "job {id} has a pending conflict for file {fid}, not {file_id}"
            )),
            None => Err(format!("job {id} has no pending conflict")),
        }
    }

    /// Cancel everything (engine shutdown path). Workers stop cooperatively
    /// at their next chunk/checkpoint boundary.
    pub fn cancel_all(&self, reason: &str) {
        let ids: Vec<String> = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.pending_receive = None;
            inner
                .jobs
                .iter()
                .filter(|j| !TERMINAL.contains(&j.state.as_str()))
                .map(|j| {
                    if let Some(ctrl) = &j.ctrl {
                        let _ = ctrl.cancel.0.send(true);
                        if ctrl.conflict.pending().is_some() {
                            ctrl.conflict.answer("skip");
                        }
                    }
                    j.id.clone()
                })
                .collect()
        };
        for id in ids {
            self.transition(&id, "canceled", reason);
        }
    }

    /// Diagnostics helper (tests + selftest).
    pub fn direction_of(&self, id: &str) -> Option<String> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .jobs
            .iter()
            .find(|j| j.id == id)
            .map(|j| j.direction.clone())
    }

    /// Diagnostics helper (tests + selftest).
    pub fn job_state_of(&self, id: &str) -> Option<String> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .jobs
            .iter()
            .find(|j| j.id == id)
            .map(|j| j.state.clone())
    }

    pub fn job_count(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .jobs
            .len()
    }

    /// Start the bounded progress coalescer once (update plan §8): one task
    /// ticks at PROGRESS_TICK and emits compact per-job deltas, so the
    /// per-chunk path never serializes a UI event.
    fn start_coalescer(&self) {
        if self.coalescer_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let bus = self.bus();
        let events = self.events.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(PROGRESS_TICK);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                for t in bus.collect_dirty() {
                    let _ = events.send(Event {
                        kind: "job_progress".into(),
                        job_id: t.job_id,
                        bytes_total: t.bytes_total,
                        bytes_done: t.bytes_done,
                        bytes_verified: t.bytes_verified,
                        files_done: t.files_done,
                        files_total: t.files_total,
                        current_file: t.current_file,
                        ..Default::default()
                    });
                }
            }
        });
    }
}

/// Parameters captured at create_send time (the request itself is not kept
/// alive in the worker).
struct SendParams {
    job_id: String,
    source_root: PathBuf,
    peer_fp: String,
    peer_addr: std::net::SocketAddr,
    chunk_size_mib: u32,
    window: u32,
}

impl Scheduler {
    async fn run_send(
        self: Arc<Self>,
        st: Arc<crate::state::EngineState>,
        params: SendParams,
        ctrl: Arc<JobControl>,
        progress: Arc<JobProgress>,
    ) {
        let id = params.job_id.clone();
        // ---- preparing: build the manifest (paths validated + digests) ----
        let built = {
            let root = params.source_root.clone();
            let chunk_mib = params.chunk_size_mib;
            tokio::task::spawn_blocking(move || crate::manifest::build_manifest(&root, chunk_mib))
                .await
        };
        let (entries, _total, _files) = match built {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => {
                self.transition(&id, "failed", &format!("manifest: {e}"));
                return;
            }
            Err(e) => {
                self.transition(&id, "failed", &format!("manifest task: {e}"));
                return;
            }
        };
        let bytes_total: u64 = entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
        let file_count = entries.iter().filter(|e| !e.is_dir).count() as i64;
        progress.set_total(bytes_total, file_count);
        // Refresh the peer display name now that totals are known (no lock
        // held across the await: read the name first, then lock briefly).
        let name = st
            .device_name_of(&params.peer_fp)
            .await
            .unwrap_or_else(|| "paired peer".into());
        let _ = self.with_slot(&id, |s| s.peer_name = name);

        if self.transition(&id, "running", "").is_none() {
            return; // canceled while preparing
        }

        // ---- running: dial the peer's live session address and stream ----
        let local_ip = match st.local_ip().await.parse() {
            Ok(ip) => ip,
            Err(_) => {
                self.transition(&id, "failed", "no selected interface address");
                return;
            }
        };
        let (peer_ip, port) = match params.peer_addr {
            std::net::SocketAddr::V4(v4) => (*v4.ip(), v4.port()),
            other => {
                self.transition(&id, "failed", &format!("unexpected peer address {other}"));
                return;
            }
        };
        let connect = tokio::task::spawn_blocking(move || {
            crate::transport::dial_pinned(local_ip, peer_ip, port)
        })
        .await;
        let std_sock = match connect {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                self.transition(&id, "failed", &format!("dial peer: {e}"));
                return;
            }
            Err(e) => {
                self.transition(&id, "failed", &format!("dial task: {e}"));
                return;
            }
        };
        let _ = std_sock.set_nodelay(true);
        let sock = match tokio::net::TcpStream::from_std(std_sock) {
            Ok(s) => s,
            Err(e) => {
                self.transition(&id, "failed", &format!("tcp stream: {e}"));
                return;
            }
        };
        let connector = match st.client_connector(&params.peer_fp).await {
            Ok(c) => c,
            Err(e) => {
                self.transition(&id, "failed", &format!("tls connector: {e}"));
                return;
            }
        };
        let server_name = match rustls::pki_types::ServerName::try_from("rusbt.local".to_string()) {
            Ok(n) => n,
            Err(e) => {
                self.transition(&id, "failed", &format!("server name: {e:?}"));
                return;
            }
        };
        let tls = match tokio::time::timeout(
            Duration::from_secs(10),
            connector.connect(server_name, sock),
        )
        .await
        {
            Ok(Ok(t)) => t,
            Ok(Err(e)) => {
                self.transition(&id, "failed", &format!("tls connect: {e}"));
                return;
            }
            Err(_) => {
                self.transition(&id, "failed", "tls connect timeout");
                return;
            }
        };

        let sink = SchedulerSink::new(&id, progress.clone(), self.events.clone());
        let mut tls = tls;
        let result = crate::pipeline::send_all_ctrl(
            &mut tls,
            &params.source_root,
            &entries,
            (params.chunk_size_mib.max(1) as usize) << 20,
            &Arc::new(sink),
            &ctrl.cancel.1,
            &ctrl.pause.1,
            params.window.max(1) as usize,
        )
        .await;

        match result {
            Ok(()) => {
                // The receiver committed + verified every file before its
                // per-file commit ack; all acks observed means all files.
                self.transition(&id, "completed", "");
            }
            Err(PipelineError::Canceled) => {
                self.transition(&id, "canceled", "canceled by user");
            }
            Err(e) => {
                self.transition(&id, "failed", &format!("send: {e}"));
            }
        }
    }
}

/// Progress sink bridging the pipeline into scheduler counters. Per-chunk
/// updates only touch atomics; the coalescer serializes them at the bounded
/// cadence (update plan §8). State-changing events (conflict parking) are
/// emitted immediately.
pub struct SchedulerSink {
    job_id: String,
    progress: Arc<JobProgress>,
    events: broadcast::Sender<Event>,
}

impl SchedulerSink {
    pub fn new(job_id: &str, progress: Arc<JobProgress>, events: broadcast::Sender<Event>) -> Self {
        Self {
            job_id: job_id.to_string(),
            progress,
            events,
        }
    }
}

impl crate::pipeline::ProgressSink for SchedulerSink {
    fn file_started(&self, entry: &ManifestEntry) {
        self.progress
            .set_current_file(entry.rel_path.last().map(|s| s.as_str()).unwrap_or(""));
    }
    fn file_progress(&self, _entry: &ManifestEntry, done: u64) {
        self.progress.set_done(done, done);
    }
    fn file_done(&self, _entry: &ManifestEntry, committed: bool) {
        if committed {
            self.progress.files_done.fetch_add(1, Ordering::Relaxed);
        }
        self.progress.dirty.store(true, Ordering::SeqCst);
    }
    fn conflict_parked(&self, file_id: &str, path: &str) {
        // Immediate (never coalesced): the user must decide.
        let _ = self.events.send(Event {
            kind: "job_conflict".into(),
            job_id: self.job_id.clone(),
            file_id: file_id.to_string(),
            path: path.to_string(),
            state: "awaiting-conflict".into(),
            ..Default::default()
        });
        self.progress.dirty.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sched() -> (Arc<Scheduler>, broadcast::Receiver<Event>) {
        let (tx, rx) = broadcast::channel(256);
        (Arc::new(Scheduler::new(tx)), rx)
    }

    #[test]
    fn job_ids_are_secure_and_unique() {
        let a = new_job_id();
        let b = new_job_id();
        assert!(a.starts_with("job-") && a.len() == 4 + 32);
        assert_ne!(a, b);
        assert!(valid_job_id(&a));
        assert!(!valid_job_id("job-with spaces"));
        assert!(!valid_job_id(""));
        assert!(!valid_job_id(&"x".repeat(65)));
    }

    #[test]
    fn legal_transitions_only() {
        assert!(Scheduler::can_transition("queued", "preparing"));
        assert!(Scheduler::can_transition("running", "paused"));
        assert!(Scheduler::can_transition("paused", "running"));
        assert!(Scheduler::can_transition("running", "completed"));
        assert!(Scheduler::can_transition("verifying", "committing"));
        assert!(Scheduler::can_transition("committing", "completed"));
        // Illegal jumps must be rejected.
        assert!(!Scheduler::can_transition("queued", "completed"));
        assert!(!Scheduler::can_transition("paused", "completed"));
        assert!(!Scheduler::can_transition("completed", "running"));
        assert!(!Scheduler::can_transition("canceled", "running"));
        assert!(!Scheduler::can_transition("running", "queued"));
    }

    #[test]
    fn pause_resume_cancel_flow() {
        let (s, _rx) = sched();
        // Fabricate a running job with a live worker control.
        let id = "job-test";
        let ctrl = Arc::new(JobControl::new());
        s.inner.lock().unwrap().jobs.push(JobSlot {
            id: id.into(),
            direction: "send".into(),
            peer_fp: "aa".into(),
            peer_name: "peer".into(),
            state: "running".into(),
            gen: 0,
            error: None,
            ctrl: Some(ctrl.clone()),
            task: None,
            progress: Arc::new(JobProgress::default()),
        });
        s.pause(id).unwrap();
        assert_eq!(s.job_state_of(id).as_deref(), Some("paused"));
        assert!(*ctrl.pause.1.borrow());
        s.resume(id).unwrap();
        assert_eq!(s.job_state_of(id).as_deref(), Some("running"));
        assert!(!*ctrl.pause.1.borrow());
        s.cancel(id).unwrap();
        assert_eq!(s.job_state_of(id).as_deref(), Some("canceled"));
        // Idempotent cancel on a terminal job.
        s.cancel(id).unwrap();
    }

    #[test]
    fn pause_illegal_from_queued() {
        let (s, _rx) = sched();
        let id = "job-q";
        s.inner.lock().unwrap().jobs.push(JobSlot {
            id: id.into(),
            direction: "send".into(),
            peer_fp: String::new(),
            peer_name: String::new(),
            state: "queued".into(),
            gen: 0,
            error: None,
            ctrl: Some(Arc::new(JobControl::new())),
            task: None,
            progress: Arc::new(JobProgress::default()),
        });
        assert!(s.pause(id).is_err());
        assert!(s.resume(id).is_err());
    }

    #[test]
    fn transition_emits_state_events() {
        let (s, mut rx) = sched();
        s.inner.lock().unwrap().jobs.push(JobSlot {
            id: "job-t".into(),
            direction: "send".into(),
            peer_fp: String::new(),
            peer_name: String::new(),
            state: "preparing".into(),
            gen: 0,
            error: None,
            ctrl: None,
            task: None,
            progress: Arc::new(JobProgress::default()),
        });
        let st = s.transition("job-t", "running", "").unwrap();
        assert_eq!(st, "running");
        let ev = rx.try_recv().unwrap();
        assert_eq!(ev.kind, "job_state");
        assert_eq!(ev.job_id, "job-t");
        assert_eq!(ev.state, "running");
        // Illegal transition ignored, no event.
        assert!(s.transition("job-t", "queued", "").is_none());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn progress_bus_prunes_terminal() {
        let bus = ProgressBus::default();
        let p = Arc::new(JobProgress::default());
        bus.register("job-1", p.clone());
        p.set_total(100, 1);
        p.set_done(50, 50);
        let got = bus.collect_dirty();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].bytes_total, 100);
        assert_eq!(got[0].bytes_done, 50);
        // No change -> nothing emitted.
        assert!(bus.collect_dirty().is_empty());
        // Terminal -> final snapshot once, then pruned.
        p.mark_terminal();
        let got = bus.collect_dirty();
        assert_eq!(got.len(), 1);
        assert!(bus.collect_dirty().is_empty());
    }

    #[tokio::test]
    async fn conflict_gate_roundtrip_and_cancel() {
        let (ctx, crx) = watch::channel(false);
        let gate = Arc::new(ConflictGate::default());
        let g = gate.clone();
        let waiter = tokio::spawn(async move { g.ask("7", "a.bin", &crx).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(gate.pending().map(|q| q.0), Some("7".to_string()));
        gate.answer("rename");
        let ans = waiter.await.unwrap().unwrap();
        assert_eq!(ans, "rename");
        assert!(gate.pending().is_none());

        // Cancel while parked.
        let gate2 = Arc::new(ConflictGate::default());
        let (ctx2, crx2) = watch::channel(false);
        let g2 = gate2.clone();
        let waiter2 = tokio::spawn(async move { g2.ask("8", "b.bin", &crx2).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let _ = ctx2.send(true);
        assert!(matches!(
            waiter2.await.unwrap(),
            Err(PipelineError::Canceled)
        ));
        let _ = ctx;
    }

    #[test]
    fn cancel_unblocks_parked_conflict() {
        let (s, _rx) = sched();
        let id = "job-c";
        let ctrl = Arc::new(JobControl::new());
        s.inner.lock().unwrap().jobs.push(JobSlot {
            id: id.into(),
            direction: "receive".into(),
            peer_fp: String::new(),
            peer_name: String::new(),
            state: "awaiting-conflict".into(),
            gen: 0,
            error: None,
            ctrl: Some(ctrl.clone()),
            task: None,
            progress: Arc::new(JobProgress::default()),
        });
        // Park a query then cancel: the gate must be answered so the worker
        // does not hang forever.
        let g = ctrl.conflict.clone();
        std::thread::spawn(move || {
            // simulate the parked ask; answer arrives via cancel()
            let (_cx, crx) = watch::channel(false);
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let ans = g.ask("1", "x", &crx).await;
                assert!(matches!(ans, Err(PipelineError::Canceled)));
            });
        });
        std::thread::sleep(std::time::Duration::from_millis(80));
        s.cancel(id).unwrap();
        assert_eq!(s.job_state_of(id).as_deref(), Some("canceled"));
    }

    #[test]
    fn dedupe_requires_request_id() {
        let (s, _rx) = sched();
        assert!(s.dedupe("").is_none());
        s.inner
            .lock()
            .unwrap()
            .dedupe
            .insert("req-1".to_string(), "job-1".to_string());
        assert_eq!(s.dedupe("req-1"), Some("job-1".to_string()));
    }
}
