# Testing matrix

Labels per the brief: **PASS** = executed and passed with evidence ·
**FAIL** = executed and failed · **BLOCKED** = required environment
unavailable · **NOT RUN** = not executed · **SIMULATED** = mock/loopback
execution, never hardware proof.

## A. Unit / automated (executed in this repository, Linux dev host)

| Test | Command | Status |
| --- | --- | --- |
| Rust engine: protocol framing, chunk digests, tamper rejection | `cargo test --locked` | PASS (36/36) |
| Rust engine: loopback end-to-end (TLS mutual auth, manifest, verified transfer, commit, skip policy, cancel+resume) | `rusbt-engine --selftest-loopback` | PASS (SIMULATED/loopback) |
| Rust engine: journal replay, torn line tolerance, corruption fail-closed, regression rejection | `cargo test` | PASS |
| Rust engine: path-safety boundary (traversal/UNC/ADS/reserved/trailing) | `cargo test` | PASS |
| Rust engine: manifest walk (unicode, symlinks rejected, digests) | `cargo test` | PASS |
| Rust engine: staging commit/truncation/conflict policies | `cargo test` | PASS |
| Rust engine: discovery announcement codec bounds | `cargo test` | PASS |
| Rust engine: Go-generated cert DER walk + SPKI digest pin | `cargo test` | PASS |
| Rust clippy `-D warnings`, `cargo fmt --check` | CI commands | PASS (dev host) |
| Go: link state machine transitions (cable removal, resume, no-false-advance) | `go test ./internal/state/` | PASS |
| Go: queue model (monotonic bytes, conflict/pause, unknown jobs) | `go test` | PASS |
| Go: adapter classification (USB4NET/TB3/bridge/ordinary/Wi-Fi/loopback, 169.254 insufficiency) | `go test ./internal/classify/` | PASS |
| Go: mutual TLS handshake (paired / unpaired / wrong fingerprint / TLS1.3-only) | `go test ./internal/identity/` | PASS |
| Go: peer store pair/revoke/persistence/bad-input | `go test` | PASS |
| Go: IPC frame bounds + handshake vs fake engine + integrity pinning | `go test ./internal/engine/` | PASS |
| Go fuzz: `FuzzDecodeFrame` (246k execs), `FuzzClassify` (15.7k execs), 10 s each | `go test -fuzz` | PASS (no findings) |
| Frontend: vitest unit tests (formatting, state labels) | `npm test` | PASS (8/8) |
| Frontend: `tsc --noEmit` + production build | `npm run build` | PASS |
| Go compile+vet for Windows target (all windows-only code) | `GOOS=windows go build/vet ./...` | PASS |
| Windows-target Rust compile | `cargo check --target x86_64-pc-windows-msvc` | BLOCKED (needs MSVC `lib.exe`; CI builds natively) |

## B. Windows integration (hosted runner) — workflow authored

| Gate | Status |
| --- | --- |
| Go tests execute natively on windows-2025 (incl. platform code) | NOT RUN (workflow never executed) |
| Rust tests + loopback selftest on windows-2025 | NOT RUN |
| PE machine-type verification (0x8664) | NOT RUN |
| `RUSBT.exe --version` / `rusbt-engine.exe --version` smoke | NOT RUN |
| Portable ZIP assembly + SHA-256 | NOT RUN |
| SBOM generation (Go/npm/cargo) | NOT RUN |
| CodeQL (go, javascript-typescript) | NOT RUN |
| govulncheck v1.11.0 / cargo-audit 0.23.0 | NOT RUN |

## C. Physical two-PC Windows 11 hardware tests — mandatory before any
"USB4 verified" claim

| Gate | Status |
| --- | --- |
| USB4/Thunderbolt controllers + certified cable on both endpoints | BLOCKED (no hardware) |
| Windows enumerates the USB4 P2P adapter; link-local addressing | BLOCKED |
| Bidirectional peer reachability on that interface only | BLOCKED |
| Discovery + pairing from both sides | BLOCKED |
| Large file / many small files / unicode+long paths / empty file / >4 GiB | BLOCKED |
| Unplug mid-transfer → verified resume, no corruption or duplicates | BLOCKED |
| BLAKE3 verification of every completed file | BLOCKED |
| Insufficient space / permission denied destinations | BLOCKED |
| HDD vs SATA SSD vs NVMe throughput matrix + NTTTCP baseline | BLOCKED |
| 2 h soak, connect/disconnect cycles, suspend/resume | BLOCKED |

**Bottom line**: the transfer core and the trust model are executed and
verified (loopback). Everything that needs Windows execution or real USB4
hardware is NOT RUN/BLOCKED and is listed as such — no physical claim is
made anywhere in this repository.
