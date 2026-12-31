# Security Policy

## Reporting a vulnerability

Do not open a public issue for a suspected security vulnerability. Contact the
maintainers privately (see the repository owner's preferred contact channel)
with:

- Affected component (Go app, Rust engine, protocol, CI).
- Reproduction steps or proof of concept.
- Impact assessment.

## Security posture summary

- Transfer sessions require TLS 1.3 **mutual** authentication with pinned
  SPKI-SHA-256 fingerprints; unpaired devices are refused before any file
  metadata is exchanged.
- Listener and discovery sockets bind only to the selected direct-link
  interface address (never `0.0.0.0`).
- Receiver-side path validation rejects traversal, drive prefixes, UNC/device
  paths, ADS syntax, reserved names and trailing dots/spaces; destinations
  must stay inside the user-selected root.
- Private keys are stored with Windows DPAPI (user scope); the engine holds
  key material in memory only.
- Manifests are untrusted input: length-bounded frames, strict parsing, no
  execution of received content.

See `docs/security.md` for the full threat model and
`docs/testing-matrix.md` for gate status (PASS/FAIL/BLOCKED/NOT RUN).

## Scope notes

- RUSBT never modifies firewall policy, network profiles, IP configuration,
  or USB4 drivers. Any firewall interaction is opt-in and narrowly scoped.
- Builds are unsigned unless signing infrastructure is explicitly configured;
  checksums are published alongside artifacts.
- The bundled test identities under `engine/src/testdata/` are for automated
  tests only and are not used by production code paths.
