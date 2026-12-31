# Changelog

Only verified changes are recorded here. No entry is added for behavior that
has not been executed against the relevant gates.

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
