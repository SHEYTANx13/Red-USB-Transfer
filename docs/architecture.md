# Architecture

## Process model

Two processes, one purpose each — the UI is insulated from the high-
throughput data plane, and no fragile Go↔Rust in-process ABI exists.

```
┌────────────────────────────┐        ┌───────────────────────────────┐
│  RUSBT.exe (Go + Wails v3) │  IPC   │  rusbt-engine.exe (Rust)      │
│                            │◄──────►│                               │
│  Wails window + React UI   │ control│  TLS 1.3 transfer data plane  │
│  link state machine        │  only  │  peer discovery + sessions    │
│  adapter scan/classify     │        │  manifest, chunking, journal  │
│  identity + pair store     │        │  BLAKE3, staging, commit      │
│  settings, queue UI, logs  │        │  benchmarks, structured logs  │
└────────────────────────────┘        └───────────────┬───────────────┘
        │ Windows APIs (read-only)                    │ TCP/TLS on the
        │ GetAdaptersAddresses, SetupAPI correlation, │ selected USB4NET
        │ CM_Register_Notification, DPAPI             │ interface only
        └─────────────────────────────────────────────┘
```

- **Control plane** (`\\.\pipe\rusbt-<user-hash>-ctl`, JSON Lines, 4 MiB
  bound): commands and events only — never file payloads. Schema:
  [protocol/ipc.md](../protocol/ipc.md).
- **Data plane**: engine↔engine TCP + TLS 1.3 on the USB4NET interface,
  framed per [protocol/protocol.md](../protocol/protocol.md).

## Go side (`main.go`, `app/`, `internal/`)

| Package | Responsibility |
| --- | --- |
| `internal/state` | pure link state machine (8 states, brief §4) + queue model — fully unit-tested |
| `internal/classify` | pure multi-signal adapter classification with evidence trails |
| `internal/linkscan` | provider-based scans, snapshot diffing (Delta), debounced reconcile loop |
| `internal/platform/windows` | GetAdaptersAddresses, SetupAPI/registry correlation, CM + IP-change notifications, DPAPI, WebView2 detection |
| `internal/identity` | device key pair, self-signed cert, SPKI fingerprint, DPAPI-protected storage, peer trust store, TLS configs |
| `internal/engine` | supervisor (hash-pinned launch, sanitized env), pipe/unix control channels, version handshake |
| `internal/config` / `internal/logging` | per-user settings (AppData or `--portable`), rotating JSON logs with redaction |

Detection flow: PnP/IP notifications + a 3 s reconciliation scan produce a
`linkscan.Delta`; the state machine consumes deltas; UI events mirror state.
Peer presence is reported by the engine; trust is decided solely by the
pairing store plus user confirmation on both endpoints.

## Rust side (`engine/src`)

| Module | Responsibility |
| --- | --- |
| `server`/`control` | named-pipe/unix control server, dispatch, fail-closed replies |
| `state` | identity, selected interface, trust set, TLS listener + discovery announcer |
| `transport` | interface-pinned TCP bind/dial, TLS 1.3 configs, SPKI fingerprint verifier |
| `protocol` | length-prefixed framing, 20 message types, chunk encode/decode with digests |
| `manifest`/`pathcheck` | sender enumeration (no reparse points) and the receiver path-safety boundary |
| `pipeline` | frame-driven receiver, sequential sender, resume offsets, digest gates |
| `journal`/`store` | crash-safe journal (append+fsync, replay validation), staging + atomic commit |
| `discovery` | interface-scoped UDP announcements (untrusted hints) |
| `bench`/`selftest` | synthetic benchmarks and the loopback end-to-end proof |

## Sessions and the scheduler (engine)

The engine tracks LIVE peer sessions (authenticated TLS + current trust +
frames flowing) in a registry with heartbeat liveness and 90 s idle reaping.
`has_peer_session` is registry-only: a trusted-but-idle listener is never a
session. The scheduler owns the job queue end-to-end: secure-random job
ids, request-id dedupe, the legal state machine
(queued→preparing→running→paused/awaiting-conflict→verifying→committing→
completed, plus failed/canceled), bounded active-job limits, cooperative
pause/resume/cancel, and an `ask` conflict gate answered from the UI.
Senders dial the peer's live session address; receivers fail closed unless
a receive job was prepared first (no unsolicited transfers). Progress
events are coalesced (150 ms compact deltas; state changes immediate).

## Lifecycle

1. `RUSBT.exe` parses flags (`--version`, `--diagnostics`, `--portable`,
   `--verbose`), sets up logging and settings, loads/creates the identity.
2. `--diagnostics` prints the adapter classification JSON and exits (the
   Phase-0 feasibility tool; no UI, no claims).
3. Wails starts the AppService: scanner + notifications begin (initial full
   enumeration catches already-connected links), the engine launches with a
   hash check and completes the version handshake.
4. UI reflects backend events only; closing the app stops scanner + engine
   via a graceful shutdown handshake (bounded timeout, then kill).
5. Engine crash: UI stays alive, marks the engine offline; restart happens
   only after journal reconciliation (never during unknown commit state).
