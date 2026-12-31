# Execution cycles — evidence record

Concise evidence per cycle (brief §13/§17.13): findings, decisions, and
residual risks. Chain-of-thought is intentionally excluded.

## Pre-implementation cycles

1. **Research** — Verified from primary sources: Wails v3.2.0 (released
   2026-12-23; changelog requires Go ≥ 1.26.10/1.27.3 — satisfied by the
   1.27.5 pin), Go 1.27.5 (security release, 2026-12-08), Rust 1.101.0
   (2026-12-24), Microsoft USB4 inter-domain facts (compatible ID
   `USB4\USB4NET`, driver `USB4P2PNetAdapter.sys`, link-local addressing,
   NTTTCP 8-stream/60000-byte/60 s guidance, hostname-routing warning),
   tokio 1.55.1 / rustls 0.23.49 / blake3 1.8.9 current stable, npm
   @wailsio/runtime@3.2.0. Wails v3.2.0 Go API confirmed against the
   upstream repo at tag v3.2.0 (Options/Services/Window/Event/Dialog).
   Decision: pins locked; RDMA-over-USB4 excluded per brief.
2. **Plan** — Two-process architecture, IPC schema first, pure-logic
   packages (state/classify/pathcheck/journal/protocol) with tests before
   platform glue; detection proof (classify + scan + diagnostics CLI)
   ordered before transfer work; repo layout per brief §17.9.
3. **Failure analysis** — Enumerated: unsupported cable (honest
   DISCONNECTED state), missing USB4 adapter, peer absent, route leakage
   (interface-bound sockets only), firewall denial (manual guidance),
   disconnect (INTERRUPTED + journal), disk full, source mutation,
   corrupted partial state (staging + atomic rename), malicious manifest
   (pathcheck), engine crash (supervisor + reconcile), version mismatch
   (fail-closed hello). Safe behavior defined for each and encoded in the
   state machine / pipelines.
4. **Innovation (evidence-based)** — Delta-based scan diffing (no missed
   events, no hot polling), evidence-trail classification records,
   deterministic staging names enabling crash-safe resume, frame-driven
   receiver with sender-side resume offsets, hash-pinned engine launch.
   No custom drivers, no unsafe system modifications.
5. **Recheck** — Re-validated every version and API from sources; fixed
   discovered contradictions: tokio "1.55.1 observed" matched the live
   index; wails changelog Go requirement satisfied; `MIB_IPINTERFACE_ROW`
   layout pulled from Microsoft docs before implementing the notification
   wrapper; rustls 0.23 verifier signatures confirmed from the vendored
   source. Remaining unknowns documented (named-pipe ACL defaults).
6. **Enhancement** — Trimmed scope to first-release honesty: bridge-cable
   profiles are opt-in only, conflict Ask/Replace flows through the UI,
   diagnostics panel exposes per-adapter evidence instead of marketing
   numbers.
7. **Stabilization** — Fault-injection matrix authored (tests/fault-
   injection), bounded resources everywhere, cooperative cancellation,
   journal fail-closed replay, CI gate order defined so frontend build
   precedes go:embed compilation.
8. **Final refinement** — Scope frozen: USB4NET + TB3 + opt-in bridge
   profiles for v1; loopback selftest as the executable proof; blockers
   listed (hardware, hosted-CI execution).

## Post-implementation recheck cycles

1. **Research (actual artifacts)** — Full test suites executed: 36/36 Rust,
   all Go packages, 8/8 vitest, `cargo run -- --selftest-loopback` green
   end-to-end after five real protocol bugs were found and fixed by
   running it (missing ManifestEntry for files, FileBegin ordering, empty-
   file staging, resume temp naming, staged-size tracking).
2. **Verification matrix** — docs/testing-matrix.md maps every brief gate
   to a status label with evidence.
3. **Adversarial review** — Path fuzzing + frame fuzzing (246k execs) run;
   unpaired-peer refusal, wrong-fingerprint refusal, oversized-frame
   refusal all executed as tests; asset exclusions audited before
   packaging.
4. **Targeted fixes** — Each failing loopback run produced a fix + retained
   regression coverage in the unit suite.
5. **Recheck fixes** — Selftest rerun after every fix; `cargo clippy -D
   warnings`, `cargo fmt --check`, `GOOS=windows go vet` clean at the end.
6. **Performance** — No throughput claims published; benchmark modes
   implemented (hash/disk) for future measurement; tuning deferred to
   hardware evidence per brief.
7. **Stabilization** — Journal corruption/torn-tail/regression tests,
   fault-injection matrix, bounded-concurrency defaults recorded.
8. **Final refinement** — Repository audit: one RUSBT root, one build
   workflow, lockfiles committed, no caches/secrets/binaries, ZIP +
   checksum produced and verified (see verification report).
