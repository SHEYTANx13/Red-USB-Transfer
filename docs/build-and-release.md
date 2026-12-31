# Build and release

## Pinned toolchains (verified 2026-12-31)

| Tool | Version | Verification |
| --- | --- | --- |
| Go | **1.27.5** (2026-12-08, security release) | go.dev release history / golang-announce |
| Rust | **1.101.0** (2026-12-24) | blog.rust-lang.org |
| Wails | **v3.2.0** (2026-12-23, stable; requires Go ≥ 1.26.10) | wails.io changelog + GitHub releases; never nightly |
| @wailsio/runtime | **3.2.0** (lockstep with the CLI/module) | npm |
| Node | 26.15.1 LTS in CI; frontend packages pinned via `frontend/package-lock.json` | npm ci (frozen) |
| Runner | `windows-2025` hosted x64 (Windows Server 2025 — explicitly **not** a Windows 11 client) | actions runner images |

Rust crates resolve through `engine/Cargo.lock` (`--locked` everywhere);
tokio 1.55.1, rustls 0.23.49 (ring provider), blake3 1.8.9, socket2 0.6.3
are the reviewed pins at implementation time.

## Local build

```bash
# frontend
cd frontend && npm ci && npm run build        # emits frontend/dist (go:embed source)
# go (Windows target)
GOOS=windows go build -trimpath -o bin/RUSBT.exe .
# rust engine
cd engine && cargo build --release --locked   # rusbt-engine
```

The Go build embeds `frontend/dist` (a `.gitkeep` keeps the pattern
compilable before the first frontend build) and pins the engine SHA-256 at
release time via `-ldflags "-X rusbt/internal/engine.expectedEngineSHA=<sha256>"`.
Dev builds without the pin log a warning and record the hash instead.

## CI (` .github/workflows/build-windows.yml`)

Gates in order: frontend (npm ci → lint → vitest → vite build) → Go
(gofmt, vet, test) → Rust (fmt --check, clippy -D warnings, test --locked,
loopback selftest) → engine release build → engine hash → app build with
pinned hash → **PE machine check (0x8664)** → `--version` smoke tests →
portable ZIP + SHA-256 → SBOMs (govulncheck v1.11.0, cyclonedx-gomod
v1.12.0, cargo SBOM script, npm inventory) → artifact upload.

Actions are pinned to verified full commit SHAs (v5.0.0 checkout,
v5.5.0 setup-go, v4.4.0 setup-node, v4.6.2 upload-artifact, v4.3.0
download-artifact, v3.30.6 codeql-action, v4.7.3 dependency-review-action);
`contents: read` everywhere except the isolated draft-release job.

## Portable artifact

`RUSBT-portable-win-x64.zip` contains `RUSBT.exe`, `rusbt-engine.exe`,
`VERSION.json` (both SHA-256 hashes), `LICENSE`, and `README.txt` — nothing
else is required on a clean Windows 11 x64 machine (WebView2 presence is
detected at startup with an actionable message; it is not bundled).
Settings/logs go to `%LocalAppData%\RUSBT\` unless `--portable`.

## Release policy

- Releases are draft-only, manual `workflow_dispatch` on a tag.
- Binaries are unsigned unless signing infrastructure is legitimately
  configured; checksums are always published.
- No push to main, no tag creation, and no release publication happens
  from the agent — the user performs repository creation and push after
  review.
