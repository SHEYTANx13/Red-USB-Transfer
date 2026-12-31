# Red USB Transfer (RUSBT)

Direct PC-to-PC file and folder transfer between two Windows 11 x64 machines
over a **supported high-speed USB link** — Windows 11 USB4 inter-domain
networking (USB4NET), a verified Thunderbolt 3 bridge, or a validated active
USB bridge cable profile — with automatic detection, secure pairing,
resumable verified transfers, and an honest diagnostics panel.

> **Hardware honesty first.** USB-C is a connector, not a guarantee. RUSBT
> never claims a link, speed, or peer unless the interface, address, and
> peer handshake were actually verified on that exact interface. If no
> supported link exists you get a plain "No supported direct USB link found"
> plus per-adapter rejection reasons — never a fabricated connection.

## What works today (verified in this repository)

| Capability | Status | Evidence |
| --- | --- | --- |
| Rust transfer core: manifest → chunked TLS 1.3 transfer → per-chunk + per-file BLAKE3 verification → atomic commit | **PASS (loopback)** | `rusbt-engine --selftest-loopback` (36/36 unit tests + end-to-end) |
| Interrupted transfer → journal resume at verified chunk boundary | **PASS (loopback)** | selftest phase 3-4 |
| Collision policy (skip) — existing files never overwritten silently | **PASS (loopback)** | selftest phase 2 |
| Path-safety boundary (traversal/UNC/ADS/reserved-name rejection) | **PASS** | `pathcheck` tests |
| Adapter classification (USB4NET vs ordinary NIC vs Wi-Fi) | **PASS (unit)** | `classify` tests |
| Mutual-TLS pairing trust model (unpaired = refused) | **PASS** | `identity` tests |
| Windows API integration layer (GetAdaptersAddresses, SetupAPI correlation, CM/IP notifications, DPAPI, named pipes) | **COMPILES (GOOS=windows)** | not executed on Windows in this repository's sandbox — hosted-runner and two-PC tests are separate gates |
| GitHub Actions Windows x64 build + packaging | **AUTHORED, NOT RUN** | `.github/workflows/build-windows.yml` |
| Two-PC physical USB4 hardware tests | **BLOCKED** | requires real hardware, documented in `docs/testing-matrix.md` |

Status labels follow the brief's contract: PASS / FAIL / BLOCKED / NOT RUN /
SIMULATED. Full matrix: [docs/testing-matrix.md](docs/testing-matrix.md),
honest caveats: [docs/verification-report.md](docs/verification-report.md).

## Requirements

- Two PCs with **Windows 11 x64** and USB4/Thunderbolt 3 host controllers on
  supported ports, connected with a **certified USB4 cable** (Thunderbolt 3
  cable when one PC is a Thunderbolt 3 PC).
- The WebView2 runtime (preinstalled on current Windows 11; RUSBT detects and
  explains its absence — it is **not** embedded in the portable ZIP).
- No Go/Rust/Node toolchain and no separately installed engine: the release
  ZIP contains `RUSBT.exe` + `rusbt-engine.exe` and required support files.

### Before buying or plugging a cable — compatibility checklist

1. Both PCs expose USB4 or Thunderbolt 3 over the port you plan to use
   (check OEM specs; "USB-C 10 Gbit/s data" alone is **not** USB4).
2. Cable is a **certified USB4 40 Gbit/s cable** (or Thunderbolt 3 cable for
   a TB3 PC). Passive charge-only or USB 2.0 cables do not create a PC-to-PC
   link; USB-A/USB-B connectors are host-to-device only.
3. Windows 11 with current updates on both machines (the USB4 connection
   manager and `USB4P2PNetAdapter.sys` are in-box from Windows 11).
4. A passive USB-B↔USB-C cable will **not** work. Active "transfer cables"
   only work if they enumerate a standard network adapter and you enabled
   the matching compatibility profile in RUSBT settings.

Reference: [Microsoft USB4 interdomain connections](https://learn.microsoft.com/en-us/windows-hardware/design/component-guidelines/usb4-interdomain-connections).

## Build

```
# Frontend (React + TypeScript + Vite)
cd frontend && npm ci && npm run build

# Go desktop app (needs frontend/dist built first for go:embed)
go build ./...

# Rust engine
cd engine && cargo build --release        # rusbt-engine
cargo test                                 # unit + loopback protocol tests
cargo run -- --selftest-loopback           # end-to-end loopback proof
```

Exact pinned toolchains (Go 1.27.5, Rust 1.101.0, Wails v3.2.0,
Node via lockfile) and the CI pipeline:
[docs/build-and-release.md](docs/build-and-release.md).

## Repository layout

```
main.go            desktop entry point (flags, diagnostics, Wails bootstrap)
app/               application service (Wails binding), state aliases
internal/
  state/           link state machine + transfer queue model (pure, tested)
  classify/        multi-signal adapter classification (pure, tested)
  linkscan/        scan orchestration, delta computation, reconcile loop
  identity/        device identity, DPAPI-protected keys, peer trust store
  engine/          engine supervisor, control-channel IPC, transports
  config/          per-user settings (AppData / portable)
  logging/         rotating structured logs + redaction
  platform/windows GetAdaptersAddresses, SetupAPI correlation, CM/IP notify
  platform/loader  platform selection for main/diagnostics
engine/            Rust transfer engine (protocol, pipelines, journaling)
frontend/          React + TypeScript UI (connection, queue, pairing, diag)
protocol/          wire protocol + IPC schema + JSON schemas
build/             PE verification, packaging, SBOM helpers
tests/             integration/stress/fault-injection harnesses
docs/              architecture, security, performance, testing, release
.github/workflows  build-windows.yml + security.yml (SHA-pinned actions)
```

## Usage

1. Connect both PCs with a certified USB4 cable (see checklist above).
2. Start RUSBT on both machines. The connection panel shows the exact
   detected link state; Diagnostics explains every adapter verdict.
3. On first contact both endpoints show the peer fingerprint; confirm on
   **both** PCs to pair. Unpaired devices can never read or write files.
4. Send: pick a folder → the engine manifests and verifies it. Receive:
   pick a destination → the engine stages, verifies (BLAKE3), and commits
   atomically. Interrupted transfers resume at verified boundaries.

## License

MIT — see [LICENSE](LICENSE).
