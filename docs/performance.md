# Performance

## Performance model

Sustained end-to-end throughput is bounded by the slowest stage:

```
source read → BLAKE3 hash → TLS/TCP send → link → TLS/TCP recv
            → destination write → verify → commit
```

Consequences built into the implementation:

- Sequential per-file streaming with a bounded in-flight window (v1:
  window 1, chunk size default 4 MiB, configurable 1–16 MiB). Concurrency
  increases only with benchmark evidence, never by default (brief §17.6).
- Bounded buffers everywhere: pooled 1 MiB manifest-hash buffer, per-chunk
  send buffer, journal checkpoints every chunk (small files) or 8 chunks.
  Memory does not scale with file count or file size.
- tokio's `fs` APIs are blocking calls on a blocking pool on Windows
  (documented in the brief): disk work runs through bounded worker paths;
  no claim of native overlapped disk I/O is made. IOCP remains a future
  option strictly behind measured evidence.

## Measured so far (dev host — NOT USB4 numbers)

Component measurements recorded during the 2026-12-31 scaffold run, on the
Linux dev sandbox (2 vCPU). They characterize implementation components
only and say nothing about USB4 link throughput.

| Measurement | Method | Result (dev host) |
| --- | --- | --- |
| BLAKE3 hashing throughput (8 MiB buffer) | `--benchmark hash --benchmark-seconds 2` | ~4066 MB/s (decimal) |
| Sequential disk write (temp volume, generated data) | `--benchmark disk --benchmark-seconds 2` | ~1278 MB/s |
| Loopback pipeline | `--selftest-loopback` (3 MiB + resume, TLS 1.3) | functional proof, not a throughput claim |

No target-hardware numbers are published because none were measured on
USB4 hardware yet. Every future number must state which of these it is:
**link rate** (Windows-reported), **memory-to-memory network throughput**
(NTTTCP baseline), or **disk-to-disk application throughput** (RUSBT), with
cold/warm cache labeled and repeated runs (median/p95).

## Planned benchmark methodology (physical hardware)

1. NTTTCP TCP baseline on the USB4 interface (Microsoft guidance:
   8 streams, 60,000-byte buffer, 60 s, both directions).
2. Application matrix: 1 GiB / 10 GiB single files; 10k+ small files;
   mixed trees; >4 GiB; different volume types; cold vs warm cache;
   default/Balanced/Maximum modes; median + p95 over repeated runs.
3. Compare RUSBT throughput against the NTTTCP baseline on the same
   adapter; set the "documented target fraction" only after measuring the
   storage ceiling (no universal percentage is invented).
4. Soak: ≥ 2 h mixed workload, connect/disconnect cycles, suspend/resume,
   memory/handle/thread leak checks, thermals, Windows event logs.

## Tuning rules (brief §17.6)

- One variable at a time (chunk size → window → file concurrency).
- Reduce concurrency on rising p95 latency, queue growth, CPU or disk
  saturation, or retries; reserve capacity for the UI and OS.
- UI progress events coalesced (5–10 updates/s), never one event per chunk.
- No compression by default; no process priority elevation; power
  management untouched (sleep can interrupt a transfer — warned, never
  changed).

## Chunk-window benchmark (2027-01-01 — loopback, SIMULATED, NOT USB4)

The sender pipeline now supports a bounded, per-file negotiated window
(receiver clamps via FileBegin; window 1 = previous stop-and-wait). The
loopback selftest measures 8 MiB through pinned TLS 1.3 on 127.0.0.1
(1 MiB chunks):

| window | throughput (MiB/s) | notes |
| --- | --- | --- |
| 1 | ~257 | stop-and-wait baseline |
| 2 | ~306-342 | |
| 4 | ~318-345 | default for "balanced" mode |
| 8 | ~313-363 | cap; "maximum" mode |

Run-to-run variance on a 2-core shared sandbox is several percent; treat
these numbers as mechanism proof only. They say NOTHING about USB4NET
throughput — the physical NTTTCP-vs-RUSBT matrix in the section below is
the only evidence that counts for hardware claims. Window selection may be
re-tuned once physical measurements exist; memory in flight stays bounded
at window × chunk size (max 8 × 64 MiB hard cap, default 4 × 4 MiB).
