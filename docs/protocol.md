# Protocol documentation

The protocol lives in one canonical place to avoid drift:

- **Engine ↔ engine wire protocol** (framing, message tables, transfer and
  resume flows, discovery, versioning): [protocol/protocol.md](../protocol/protocol.md)
- **App ↔ engine control-plane IPC** (named pipe, command/event schema):
  [protocol/ipc.md](../protocol/ipc.md)
- JSON schemas: [protocol/schemas/](../schemas)

Summary for reviewers:

- TLS 1.3 mutual authentication with SPKI-SHA-256 pinning; identity is
  never hostname/IP/description.
- Length-prefixed frames with hard caps; control JSON ≤ 4 MiB; chunk
  frames ≤ 64 MiB; violations terminate the session.
- Receiver-side path validation is a security boundary (no absolute/UNC/
  device/ADS/reserved/traversal paths; containment inside the destination
  root; reparse points refused).
- BLAKE3 per chunk (id + offset + bytes) and per file before commit;
  staging + atomic rename; journal-driven resume only after revalidation.
- Bounded negotiated chunk window (1-8, receiver-clamped, stop-and-wait
  fallback) — ordering and durability semantics unchanged.
- Live-session semantics: heartbeat + 90 s idle reap; `trusted && listening`
  is never reported as a connected peer; conflicts park the job on an
  explicit user decision (never silent overwrite).
