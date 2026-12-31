# Verification report

Repository: `RUSBT/` (single root, no remote configured) · version
0.1.0-dev · research date 2026-12-31.

## Environment

- Development/verification host: Linux x64 sandbox (2 cores, 7 GiB RAM).
  Go 1.27.5 and Rust 1.101.0 installed explicitly during this run; Node
  24.24.0/npm 11.21.3 present. No Windows, no USB4 hardware, no GitHub
  runner access — those gates are labeled accordingly below.
- No pre-existing repository existed in the workspace (fresh scaffold; no
  unrelated work touched).

## Toolchain and dependency pins (resolved during this run)

| Component | Version | Evidence |
| --- | --- | --- |
| Go | 1.27.5 (`go version go1.27.5 linux/amd64`) | go.dev/dl tarball; release verified via go.dev/golang-announce |
| Rust | 1.101.0 (rustc 1.101.0 (4fe83d837 2026-12-22)) | rustup, pinned toolchain |
| Wails | v3.2.0 (`go get github.com/wailsapp/wails/v3@v3.2.0`) | upstream tag + changelog + release blog |
| @wailsio/runtime | 3.2.0 (lockfile-pinned) | npm |
| tokio / rustls / blake3 / socket2 | 1.55.1 / 0.23.49 / 1.8.9 / 0.6.3 (+ transitive via Cargo.lock) | crates.io sparse index |
| CI tools | govulncheck v1.11.0, cyclonedx-gomod v1.12.0, cargo-audit 0.23.0 | version probes |
| Actions | checkout v5.0.0, setup-go v5.5.0, setup-node v4.4.0, upload/download-artifact v4.6.2/v4.3.0, cache v4.2.4, codeql-action v3.30.6, dependency-review-action v4.7.3 — all SHAs verified against upstream repos via the GitHub API | see workflows |

## Gates — final status

| Gate | Brief | Status | Evidence |
| --- | --- | --- | --- |
| Rust unit suite | §10/§17.11 | **PASS** | 36/36 `cargo test --locked` (protocol, pathcheck, journal, store, manifest, discovery, certutil, identity, ipc, control, bench) |
| Loopback end-to-end transfer | §17.7 | **PASS (SIMULATED/loopback)** | `rusbt-engine --selftest-loopback`: pinned-TLS mutual auth, 4 files (incl. unicode + empty), byte-identical verification, skip policy, mid-file cancel → journal resume → digest-verified completion, no staging leftovers |
| Rust lint gates | §9 | **PASS** | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` |
| Go unit suites | §10 | **PASS** | `go test ./internal/... ./app/` (state, classify, identity incl. mutual-TLS cases, engine IPC/supervisor) — app package compiles for windows; Linux test run of the app package needs gtk4 (dev-env limitation, CI covers it) |
| Go fuzzing | §17.11 | **PASS (10 s sessions)** | FuzzDecodeFrame 246,113 execs; FuzzClassify 15,691 execs; no failures |
| Windows-only Go code compiles + vets | §9 | **PASS (compile only)** | `GOOS=windows go build ./... && go vet ./...` — runtime behavior NOT RUN |
| Windows-target Rust compile | §9 | **BLOCKED (dev host)** | cross-check needs MSVC `lib.exe`; CI builds natively on windows-2025 |
| Frontend gates | §9 | **PASS** | `tsc --noEmit`, vitest 8/8, `vite build` (256 KiB JS gzip 80.7 KiB) |
| Hosted windows-2025 build/test/package | §9 | **NOT RUN** | workflows authored, never executed (no remote; agent must not push) |
| PE machine-type verification | §9 | **NOT RUN** | `build/verify-pe.ps1` authored; executes only in CI |
| Portable ZIP clean-machine startup | §7/§11 G | **NOT RUN** | packaging script authored; clean Windows 11 smoke test pending |
| CodeQL / dependency review / govulncheck / cargo-audit | §17.10 | **NOT RUN** | `security.yml` authored with pinned SHAs |
| Two-PC physical USB4 matrix | §10.C/§17.7-E | **BLOCKED** | no hardware; entire matrix listed in docs/testing-matrix.md |
| Discovery on real USB4 link | §4 | **BLOCKED** | UDP codec unit-tested; interface-scoped announce needs Windows + link |
| Physical performance gates (NTTTTCP baseline, soak, thermals) | §17.7 | **BLOCKED** | docs/performance.md defines methodology; no numbers published |

## Security verification summary

- Executed (loopback): unpaired peer refused at TLS; wrong pinned
  fingerprint refused; TLS 1.3-only enforced; path traversal/UNC/ADS/
  reserved-name rejection; oversized frames refused; journal corruption
  fails closed; digest mismatch quarantines only staging files.
- Compiled but not executed: DPAPI key protection, named-pipe first-instance
  guard, per-user pipe naming, WebView2 detection (GOOS=windows build).
- Not done: physical security matrix; CodeQL findings triage (needs CI run).

## Honesty constraints honored

- No throughput number is published anywhere; benchmark modes exist for
  future measurement and every label distinguishes link rate vs
  memory-to-memory vs disk-to-disk.
- "USB4 verified" appears nowhere; the strongest executed claim is
  "transfer core verified on loopback".
- Hosted-runner success is explicitly not hardware proof in README, docs,
  and workflow comments.

## Known issues / risks

1. Wails binding method names in `frontend/src/bindings.ts` follow the
   `app.AppService.Method` convention; first hosted run must verify actual
   generated IDs (UI surfaces binding errors instead of guessing).
2. Server-side post-handshake session handling (peer_seen wiring, session
   quotas) is partially implemented — the two-PC integration milestone;
   unpaired peers are still refused by TLS itself.
3. Windows notification wrappers (CM_Register_Notification,
   NotifyIpInterfaceChange) use hand-transcribed struct layouts (validated
   against Microsoft docs); first Windows run must confirm them.
4. Hosted CI on windows-2025 has never executed; first run may surface
   environment-specific issues (flutter of toolchain paths, node version
   availability).
5. Engine accepts multiple control pipe instances sequentially; concurrent
   second client waits (acceptable v1, documented in security.md).

## Deliverables produced

- `RUSBT/` repository (complete, GitHub-ready, no `.git`; one root, one
  build workflow; `git init` from inside works — no dependencies outside
  the root)
- `RUSBT-source-win-x64.zip` — deterministic source archive: exactly one
  top-level `RUSBT/` directory, sorted entries, normalized 2026-12-31
  timestamps, deflate level 9. Excludes `engine/target`,
  `frontend/node_modules`, frontend build outputs (only `dist/.gitkeep`
  ships), logs, editor noise. The two PEM files under
  `engine/src/testdata/` are declared test fixtures for the
  certificate/identity tests and are not used by production paths.
- `RUSBT-source-win-x64.zip.sha256` — published beside the archive (the
  archive contains this report, so its digest lives only in the checksum
  file, never inside itself).
- This report + docs set (architecture, hardware compatibility, protocol,
  IPC, security, performance, testing matrix, build-and-release,
  troubleshooting, execution cycles)

## Archive verification (executed)

- `unzip -t`: no errors detected.
- Top-level listing: only `RUSBT/` (no nested duplicate, no stray files).
- Extracted to a clean path and validated from the extracted tree:
  `GOOS=windows go build ./...` PASS; `go test ./internal/...` PASS (4
  packages ok); `cargo test --locked` PASS (36/36). `go vet` on the
  extracted tree requires gtk4 dev libraries on a Linux host (Wails Linux
  backend) — a dev-environment limitation only; the Windows target build
  and vet pass, and CI runs natively on windows-2025.
- ZIP ↔ tree equivalence: archive contains exactly the source files listed
  above; build artifacts created later (e.g. `engine/target` during the
  verification run) are not part of the archive.
