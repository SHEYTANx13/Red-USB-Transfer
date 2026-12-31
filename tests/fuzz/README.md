# Fuzzing

In-repo fuzz targets (run with the stable toolchain):

- **Go**: `go test -fuzz` targets live next to the code they test:
  - `internal/classify` — adversarial adapter fact combinations.
  - `internal/engine` — IPC frame decoding (`TestDecodeFrameBounds` is the
    seed corpus; run `go test -fuzz FuzzDecodeFrame ./internal/engine/`).
  - `internal/state` — state machine transition tables (no panics on any
    event sequence).
- **Rust**: the frame/chunk decoders in `engine/src/protocol.rs` and the
  announcement decoder in `engine/src/discovery.rs` are the highest-value
  fuzz targets. A `cargo-fuzz` harness is intentionally NOT part of the
  default pipeline because it requires nightly (brief: no nightly in
  production builds); add `engine/fuzz/` with `cargo fuzz init` for local
  security testing only, and never wire it into release builds.

Property tests currently cover chunk offsets, journal replay, manifest
normalization, collision detection, and path containment (see the `tests`
modules in the engine and Go packages).
