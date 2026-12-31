# Integration tests

| Harness | Class | What it proves |
| --- | --- | --- |
| `run-loopback.sh` / `run-loopback.ps1` | SIMULATED (loopback) | full pipeline: TLS 1.3 mutual auth with pinned fingerprints, manifest build, chunked BLAKE3-verified transfer, atomic commit, skip policy, mid-file cancel + journal resume |
| hosted-runner step in `build-windows.yml` | SIMULATED (hosted Windows) | same selftest on windows-2025; PE arch check; `--version` smoke tests |

These harnesses never touch USB4 hardware. The physical two-PC matrix is
documented in `docs/testing-matrix.md` and is a separate mandatory gate
before any "USB4 verified" claim.
