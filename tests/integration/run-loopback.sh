#!/usr/bin/env bash
# Loopback integration harness (SIMULATED — never a USB4 hardware proof).
# Builds and runs the engine's end-to-end selftest: pinned TLS 1.3,
# manifest build, chunked verified transfer, atomic commit, skip policy,
# mid-file cancel and journal resume.
set -euo pipefail
cd "$(dirname "$0")/../../engine"
cargo build --locked
./target/debug/rusbt-engine --selftest-loopback
