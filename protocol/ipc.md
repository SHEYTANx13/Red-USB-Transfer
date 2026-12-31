# RUSBT Control-Plane IPC (app ↔ engine)

Version: **1** (`PROTOCOL_VERSION`, mirrored in `internal/engine/ipc.go` and
`engine/src/ipc.rs`). JSON Lines over the local control channel with a 4 MiB
frame bound.

## Transport

- Windows: named pipe `\\.\pipe\rusbt-<sha256(user)[:12]>-ctl`. The engine
  is the pipe **server**; first-instance flag prevents pipe-name hijack.
  The Go parent connects as client. Identity key material (DPAPI-decrypted
  by the parent) is delivered once via `set_identity` over this pipe and is
  held in engine memory only.
- Development/CI (non-Windows): unix socket with the same name scheme —
  explicitly a dev transport, never shipped.
- Control plane only: **file payloads never traverse this channel**.

## Requests (app → engine)

| Type | Fields | Purpose |
| --- | --- | --- |
| hello | client_version | first frame; must be `hello` |
| get_status | — | listener/port/interface snapshot |
| select_interface | if_index, local_ip | pin the direct-link interface |
| set_identity | identity_cert_pem, identity_key_pem | load device identity (memory only) |
| start_service | — | bind TLS listener + discovery on selected interface |
| stop_service | — | stop listener + announcements |
| create_transfer | job_id, direction, source_root/dest_root, include_paths, chunk_size_mib, conflict_policy | queue a job (requires an authenticated peer session) |
| pause_transfer / resume_transfer / cancel_transfer | job_id | job control |
| answer_conflict | job_id, file_id, policy (skip/rename/replace) | resolve a receiver-side collision (replace requires the UI confirmation that produced it) |
| pair_confirm / pair_reject | peer_fingerprint | trust decision relay (decision lives in the app's peer store) |
| start_benchmark | bench_mode (hash/disk), bench_seconds | safe synthetic benchmark (no user files) |
| shutdown | — | graceful exit |

## Events (engine → app)

| Type | Fields | Purpose |
| --- | --- | --- |
| hello_ack | proto, engine_version, ok, reason | handshake result (fail closed on version mismatch) |
| status | listening, port, if_index | snapshot reply |
| interface_state | if_index, link_ready | selected-interface state |
| identity_ok | fingerprint | identity loaded |
| service_state | listening, port | listener state |
| peer_seen / pair_request | fingerprint, device_name, addr, paired | presence; unpaired peers raise a UI pairing request |
| pair_result | fingerprint, ok | trust relay result |
| job_added | job{id, direction, peer_name, bytes_total, file_count} | UI queue insert |
| job_progress | job_id, bytes_total, bytes_done, bytes_verified, files_done, current_file | progress (bytes, never file-count only) |
| job_state | job_id, state, reason | terminal / paused / conflict states |
| job_conflict | job_id, file_id, path | collision requiring a user decision |
| benchmark_result | bench_result{mb_per_s, bytes} | diagnostics panel |
| engine_error | reason | surfaced verbatim to the diagnostics panel |
| shutdown_ack | — | reply to shutdown |

## Framing rules

- One JSON object per line; newline-terminated; ≤ 4 MiB.
- Unknown request types answer `engine_error` (never silence).
- The engine keeps no secrets in logs; `identity_*` fields are never logged.
