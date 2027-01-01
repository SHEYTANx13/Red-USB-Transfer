# RUSBT Wire Protocol (engine ↔ engine)

Version: **1** (`WIRE_VERSION`) · Status: implemented and exercised on loopback; two-PC hardware validation is a separate gate.

## Transport

- TCP over the **selected USB4 inter-domain (USB4NET) interface only**.
  The listener binds to the interface's link-local IPv4 address; the dialer
  binds the same local address (source-address interface pinning under the
  Windows strong host model). A host that cannot reach the peer through the
  selected interface fails — traffic is never silently rerouted over
  Wi-Fi/Ethernet.
- Every session is **TLS 1.3 mutual authentication** (`rusbt/1` ALPN).
  Certificates are RUSBT-generated self-signed ECDSA P-256 device
  certificates. Identity = SHA-256 of the certificate's SubjectPublicKeyInfo
  (64 lowercase hex chars).
  - Client side: the presented SPKI fingerprint must equal the expected
    (paired) fingerprint — hard pin, fail closed.
  - Server side: the presented fingerprint must be in the paired trust
    store — refused during the TLS handshake, before any file metadata.
- Hostnames, IPs, MACs and adapter descriptions are never identity.

## Framing

```
[u32 LE total][u16 LE msg_type][payload]
```

- `total` counts type + payload (≥ 2, ≤ 64 MiB).
- `CHUNK_DATA` payloads are binary; every other message's payload is UTF-8
  JSON capped at 4 MiB. Violations terminate the session immediately.

### Message types

| Code | Name | Payload | Direction |
| ---: | --- | --- | --- |
| 1 | HELLO | `{wire_version, engine_version, device_name, fingerprint}` | both |
| 2 | CHALLENGE | reserved (pairing bootstrap, v1 pairs via control plane) | both |
| 3 | AUTH | reserved | both |
| 4 | PAIR_CONFIRM | reserved | both |
| 5 | SESSION_READY | reserved | both |
| 6 | MANIFEST_BEGIN | `{wire_version, chunk_size, file_count, bytes_total}` | sender |
| 7 | MANIFEST_ENTRY | `ManifestEntry` (see schema) | sender |
| 8 | MANIFEST_END | `{ok: true}` | sender |
| 9 | TRANSFER_ACCEPT | reserved (v1: receiver validates inline) | receiver |
| 10 | FILE_BEGIN | `{file_id, size, blake3, resume_offset?}` | both (sender announces; receiver replies with `resume_offset`) |
| 11 | CHUNK_DATA | `[u64 file_id][u64 offset][u32 len][bytes][32B BLAKE3(file_id‖offset‖bytes)]` | sender |
| 12 | CHUNK_ACK | `{file_id, offset, ok}` | receiver |
| 13 | FILE_COMMIT | `{file_id}` | sender, and receiver's success reply |
| 14 | FILE_ABORT | `{file_id, code}` | receiver on verification failure |
| 15 | TRANSFER_PAUSE | `{}` | both |
| 16 | TRANSFER_RESUME | `{}` | both |
| 17 | TRANSFER_CANCEL | `{}` | both |
| 18 | ERROR | `{code, file_id?}` | both |
| 19 | HEARTBEAT | `{}` | both |
| 20 | GOODBYE | `{}` | both |

### Transfer flow (v1)

1. Sender: `MANIFEST_BEGIN` → one `MANIFEST_ENTRY` per entry (directories
   first) → per file: `FILE_BEGIN` ⇄ receiver `FILE_BEGIN{resume_offset}` →
   `CHUNK_DATA` ⇄ `CHUNK_ACK` (sequential, window 1) → `FILE_COMMIT` ⇄
   receiver `FILE_COMMIT` → … → `MANIFEST_END`.
2. Receiver validates every `ManifestEntry` through the path-safety
   boundary (`engine/src/pathcheck.rs`): absolute/UNC/device paths, `..`,
   drive prefixes, ADS syntax, reserved DOS names, trailing dots/spaces and
   oversized components are rejected before any byte is written; the final
   path must resolve under the user-selected destination root.
3. Files are staged as `.rusbt-tmp-<name>` in the destination directory,
   verified (per-chunk digests during transfer, whole-file digest before
   commit), flushed to disk, then atomically renamed. A partial file is
   never visible under its final name.
4. On collision the receiver applies the configured policy; `ask` pauses the
   job and requests a decision through the control plane. Replacement always
   requires explicit user confirmation.
5. Resume: the receiver journals verified offsets (`docs/` see journal), and
   re-hashes the durable prefix before trusting it. The sender seeks to the
   receiver's `resume_offset`; staged data that fails revalidation restarts
   at zero. Digest mismatch quarantines only the staging file — user data is
   never deleted by a failed transfer.

### Error handling

- Protocol violations (bad frame size, unknown type, out-of-order chunk,
  digest mismatch) answer with `ERROR`/`FILE_ABORT` and end the session.
- Retries with backoff happen at the control-plane level for transient
  network errors only; authentication failures, path rejections and digest
  mismatches are never retried blindly.
- `HEARTBEAT` keeps NAT-free direct links alive across long file operations
  and doubles as a liveness signal for the UI's INTERRUPTED state.

## Discovery (UDP, interface-scoped)

- Port **52749/udp**, multicast group **239.255.0.97**, scoped to the
  selected interface via `IP_MULTICAST_IF`; never broadcast on other
  adapters.
- Payload: `RUSBT-D1` magic + u32 length + JSON
  `{wire_version, fingerprint, device_name, tcp_port, nonce}`.
  Announcements are **untrusted hints** (≤ 4096 bytes, validated fields);
  they grant nothing and must be followed by the authenticated handshake.
- Announce cadence: 1.5 s while the service listens on the interface.

## Versioning policy

`wire_version` and the control-plane `proto` must match exactly (no
best-effort negotiation in v1). Breaking changes bump the version and the
UI explains the mismatch; each engine also reports its version string for
diagnostics.

## Chunk window (v1 extension, backward compatible)

The sender may keep a bounded number of chunks in flight per file. The
receiver still writes strictly in order and checkpoints only contiguous,
verified progress — windowing never trades away ordering or durability.

- Sender declares its request in `ManifestBegin` (`"window": n`) and per
  file in its `FileBegin` (`"window": n`), 1-8.
- The receiver clamps and echoes the effective window in its `FileBegin`
  reply (`"window": m`). A receiver that omits the field (older engine)
  forces the sender to window 1 (stop-and-wait), so v1 peers interoperate.
- Acks stay per-chunk and FIFO; the sender treats an out-of-order or
  missing ack as a protocol violation and aborts the transfer.
- In-flight memory is bounded: window × chunk size (hard caps 8 chunks,
  64 MiB chunk). No adaptive growth is enabled; tuning requires hardware
  benchmark evidence.

## Session liveness and heartbeats

An authenticated TLS connection becomes a live session only after the
trust check against the current paired set. Sessions carry the remote
address and a last-seen timestamp:

- Either side may send `Heartbeat` (JSON `{"ok": true}`); a receiver
  answers 1:1. Frames during transfers count as liveness.
- A session with no frames for 90 s is dead (cable pulled, peer killed)
  and is reaped; a reaper sweep runs every 10 s.
- Session removal on TLS closure, idle timeout, key revocation, adapter
  loss or engine shutdown; the engine never reports "connected" from
  `trusted && listening` alone.

## Conflict resolution frames

With the receiver-side policy `ask`, a destination collision parks the
job (`awaiting-conflict`):

- The receiver emits a control-plane `job_conflict` event (file id +
  destination path) to the UI and does not read further payload for that
  file until answered.
- The user's decision reaches the engine as an `answer_conflict` command
  (`skip` | `rename` | `replace`) and unblocks the job. `replace` is the
  only path that ever removes an existing destination file, and it exists
  exclusively behind that explicit user action.
- Cancellation while parked aborts the wait cleanly.
