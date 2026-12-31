# Contributing

## Ground rules (project-specific, not optional)

1. **Hardware honesty**: never claim a link, speed, peer, or "verified"
   state that was not actually measured. If you cannot run a gate, mark it
   BLOCKED/NOT RUN in `docs/testing-matrix.md` instead of guessing.
2. **No system mutations**: RUSBT never modifies IP configuration, network
   profiles, firewall posture, USB4 drivers, or power policy. Any PR that
   does is rejected by design.
3. **Stable pins only**: no nightly/beta/unpinned-latest dependencies in
   production paths. Update pins deliberately (changelog + advisories +
   tests), keeping Go/Rust/Wails/runtime in lockstep.
4. **Control plane stays small**: the local IPC carries commands and
   events, never file payloads.

## Development workflow

```bash
# quick loop
cd frontend && npm ci && npm run build   # frontend/dist must exist for go:embed
go test ./internal/...                    # Go unit suites
GOOS=windows go build ./... && GOOS=windows go vet ./...
cd engine && cargo test --locked && cargo clippy --all-targets -- -D warnings
cargo run --locked -- --selftest-loopback # end-to-end loopback proof
```

CI (`.github/workflows/build-windows.yml`) runs the same gates natively on
windows-2025 plus PE verification, smoke tests, and packaging.

## Tests

- Every bug fix lands with a regression test (see `docs/execution-cycles.md`
  for how the loopback selftest caught five protocol bugs this way).
- Fuzz targets live next to the parsers they guard; run
  `go test -fuzz FuzzDecodeFrame -fuzztime 60s ./internal/engine/`.
- New fault-injection rows go through `tests/fault-injection/README.md`.

## Commit style

Conventional, imperative, one logical change per commit; include the gate
results you ran. Do not push to main or create releases without maintainer
approval — the same rule the initial scaffold followed.
