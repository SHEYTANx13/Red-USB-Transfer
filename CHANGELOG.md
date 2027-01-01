# Changelog

Only verified changes are recorded here. No entry is added for behavior that
has not been executed against the relevant gates.

## 0.2.0-dev (branch RUSBT-01012027, 2027-01-01)

Update-plan implementation (see docs/verification-report.md §Update
2027-01-01 for evidence and honest status labels).

CI / supply chain:
- All GitHub Actions upgraded to verified full-SHA pins: checkout v7.0.1
  (SHA-256 repository support — the root cause of the failed checkout
  runs), setup-go v7.1.0, setup-node v7.2.0, dependency-review v5.0.1,
  upload-artifact v7.0.2, download-artifact v8.0.2, CodeQL v4.39.7
  (GHSA-r4rr-x8p7-qv2x remediation). Every pin verified against upstream
  tags; no mutable tags.
- Both workflows: pre-checkout diagnostics (safe metadata only), post-
  checkout git object-format diagnostics, Run-Gate log capture with
  preserved exit codes, always-run Markdown job summary, redacted
  diagnostics artifact, and a gate-report job that keeps the run red on
  any failed gate. Least-privilege permissions audited.
- Hosted CI runs remain NOT RUN (no push is permitted from this session).

Engine (Rust):
- Live peer-session registry replaces the fake `trusted && listening`
  state; sessions carry remote address and last-seen, are reaped on
  idleness/revocation/shutdown, and are the only basis for scheduling.
- Real transfer scheduler: secure-random job ids, request-id dedupe,
  legal state machine (queued→preparing→running→paused/awaiting-conflict→
  verifying→committing→completed + failed/canceled), bounded active-job
  limit, cooperative pause/resume/cancel, conflict gate for "ask" policy
  (never silently overwritten), fail-closed receive (no unsolicited
  transfers), receiver job claimed from a pending prepared job.
- Receiver TLS sessions: bounded concurrent handshakes + handshake
  timeout, heartbeat exchange, idle-timeout session reaping, trust check
  against the live trust set after the handshake, discovery listener
  emitting pair_request/peer_seen events (pairing stays explicit).
- Bounded negotiated chunk window (1-8, per-file, receiver-clamped via
  FileBegin; stop-and-wait fallback preserved) replacing the fixed
  window-of-1 sender.
- Service start/stop: idempotent, serialized, joined with bounded
  timeout; discovery + accept + reaper tasks all retained and cancelled.

Go app:
- Phased lifecycle events (UI_READY → … → PEER_SERVICE_READY) with
  background engine start, honest ENGINE_UNAVAILABLE + RetryEngine.
- Idempotent ServiceShutdown: engine shutdown request + ack wait, IPC
  close to unblock the reader, bounded reader wait, child reaping.
- Engine identity delivery (set_identity with DPAPI-decrypted PEM) — the
  engine could previously never load an identity.
- Interface binding now uses the real link-local address; the peer
  service auto-starts on a qualified USB4NET candidate.
- Queue revisions + coalesced progress deltas (150 ms, compact per-job),
  full snapshots on state changes; conflict and terminal events immediate.
- Cryptographically random job ids; window mapping by performance mode
  (balanced 4 / maximum 8); ClearCompleted for terminal history only.

Frontend:
- Event subscription BEFORE initial hydration; independent per-panel
  loads (no all-or-nothing Promise.all); revision-guarded queue updates;
  memoized job rows; measured-throughput EWMA + ETA only when meaningful;
  action buttons with pending/disabled/error feedback; conflict decision
  UI; engine-offline banner with Retry; Clear-completed control.

Verified on the Linux dev host (SIMULATED, loopback): 51/51 Rust unit
tests, clippy -D warnings, fmt, loopback selftest INCLUDING scheduler
end-to-end over real TLS + live-session registry, window benchmark
matrix 1/2/4/8 (loopback; NOT USB4 numbers), Go windows-target build+vet,
Go unit suites, frontend tsc/vitest/vite build.

NOT verified (honest gaps): hosted CI execution (no push permitted),
physical two-PC USB4 gates, Windows runtime behavior.

## 0.1.0-dev (this repository, unreleased)

Initial scaffold produced for review. Toolchains pinned: Go 1.27.5,
Rust 1.101.0, Wails v3.2.0 (npm `@wailsio/runtime` 3.2.0 in lockstep).

Implemented and verified on the development platform (Linux, loopback):
- Rust transfer engine core: manifest building, frame-driven wire protocol,
  per-chunk/per-file BLAKE3 verification, staging + atomic commit, journal
  resume, collision-skip policy, loopback TLS selftest (36/36 unit tests,
  clippy `-D warnings`, `cargo fmt --check`).
- Go: link state machine, transfer queue model, adapter classification,
  scan orchestration, identity/pairing/trust store, DPAPI wrappers,
  engine supervisor + named-pipe/unix-socket control channels, Wails v3.2.0
  service wiring (all unit tests pass; Windows-specific code compile-checked
  with GOOS=windows only).
- Frontend: React/TS UI (connection, queue, pairing, diagnostics, settings);
  tsc, vitest, production build pass.

Not yet verified (honest gaps, see docs/verification-report.md):
- Windows runtime behavior (hosted-runner smoke tests, physical two-PC
  USB4 tests) — BLOCKED: requires Windows execution and real hardware.
- GitHub Actions workflows are authored but have never executed (no remote).
- Cross-host discovery/pairing session wiring is partially implemented:
  service listens + announces, authenticated session scheduling is the
  documented two-PC milestone.
