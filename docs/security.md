# Security

## Threat model (brief §17.1)

**Assets**: user-selected files, pairing secrets and device keys, peer
identity, manifests/journals/logs, build material.

**Actors**: an unknown device on the USB4 link; a compromised peer claiming
to be the paired PC; a malicious sender of frames/manifests; a local
unprivileged process attacking the listener or engine; a malicious
dependency, Action, or artifact; hardware failure (power loss, disk full).

**Invariants (implemented)**:

1. Unpaired peers fail the TLS handshake before any file metadata flows
   (`identity.VerifyPeerCertificate`, engine `PairedClientVerifier`).
2. Identity is the SPKI-SHA-256 fingerprint of the device certificate —
   never hostname, IP, MAC, or adapter description.
3. Listener and discovery sockets bind only to the selected interface
   address; never `0.0.0.0` or all adapters.
4. TLS 1.3 only (MinVersion=MaxVersion), mutual authentication, pinned peer
   fingerprint on the client side; no manual crypto.
5. Pairing is out-of-band: both endpoints display the fingerprint and the
   user confirms on both. No silent trust-on-first-use. Revocation persists
   as audit metadata; identity change forces re-pairing.
6. Private keys live in DPAPI-protected blobs (user scope) on Windows; the
   engine receives key material once over the user-scoped pipe and keeps it
   in memory only. Non-Windows is a dev target with an explicit
   `PLAIN-DEV-ONLY` marker (not a deployment path).
7. Frames are length-bounded (4 MiB control, 64 MiB hard cap, 4 MiB control
   JSON), parsed strictly, and terminate the session on violation. Chunk
   digests cover file id + offset + bytes; acks are idempotent.
8. Receiver path validation rejects absolute/UNC/device paths, `..`, drive
   prefixes, ADS syntax, reserved names, trailing dots/spaces, control
   characters, oversized components; the resolved path must stay inside the
   destination root. Reparse points at destinations are refused.
9. No transferred content is ever executed; the protocol moves files only.
10. No administrator rights for normal operation; no drivers, services,
    scheduled tasks, or silent firewall/network-profile changes. Firewall
    guidance is manual; any future rule creation must be opt-in, scoped to
    the executable/port/interface, and removable.

**Trust boundary ownership**: pairing decisions live in the Go app's peer
store; the engine only enforces fingerprints (`is_paired` closure). The
parent verifies the engine binary hash pinned at build time and launches it
with a sanitized environment and controlled working directory.

## Known gaps (honest)

- Physical two-PC validation of the security behavior (handshake on real
  USB4NET, replug identity consistency) is BLOCKED pending hardware.
- Server-side session handling after a successful handshake (peer_seen
  event wiring, per-session quotas) is partially implemented — see
  CHANGELOG and the verification report.
- The engine accepts exactly one control client per pipe instance; a
  second simultaneous client waits for the next instance (per-user pipe
  name bounds exposure; local attacker with the same user token could
  connect — acceptable for v1, documented).
- Windows named-pipe and DPAPI code paths compile (GOOS=windows) but have
  not executed in this repository's environment.

## Logs and diagnostics

Structured JSON logs with rotation and retention; attribute names
`key|token|secret|password|private_key` are dropped; exported diagnostics
redact paths to basenames unless the user opts in; support bundles must
redact usernames, IPs, device serials, and all pairing material.
