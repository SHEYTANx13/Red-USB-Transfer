# Fault-injection matrix

Manual/agent-executed checks mapped to brief §17.7-D. Every row must be
recorded with its actual status label (PASS/FAIL/BLOCKED/NOT RUN) in
`docs/verification-report.md`; nothing is pre-marked.

| # | Injection | Expected behavior |
| --- | --- | --- |
| 1 | Unplug USB4 cable mid-chunk | state → INTERRUPTED, journal checkpoint flushed, staging preserved, no partial final file |
| 2 | Unplug during commit window | atomic rename either happened or didn't; no half-written final name |
| 3 | Kill sender process | receiver times out, keeps journal, resumes with same paired peer |
| 4 | Kill receiver process | sender cancels; receiver recovers journal on restart |
| 5 | Terminate rusbt-engine.exe | UI stays alive, marks engine offline, offers journal reconciliation before restart |
| 6 | Destination disk full mid-file | stop safely, checkpoint, preserve existing files, report exact required bytes |
| 7 | Revoke destination permissions | permission errors are terminal (no retry loops), clear report |
| 8 | Mutate source during transfer | size/identity revalidation fails the file; never mixes versions |
| 9 | Corrupt a chunk in flight | per-chunk digest mismatch → ERROR frame → retransmit after revalidation |
| 10 | Oversized frame length field | session refused before payload allocation |
| 11 | Replayed CHUNK_ACK | idempotent handling; no duplicate writes |
| 12 | Unpaired peer connects | refused at TLS handshake; pair_request surfaced to user |
| 13 | Paired peer key changes | fingerprint mismatch → fail closed → re-pairing required |
| 14 | Peer IP changes (replug) | rediscovery on the interface; same fingerprint required |
| 15 | Either PC restarts | journal recovery + temp validation on next launch |
| 16 | Windows shutdown during transfer | checkpoint + warning; never blocks shutdown indefinitely |

Hosted-runner automatable subset (1-5, 8-12 on loopback) is targeted for CI;
rows 6-7 and 13-16 need Windows execution (hosted or physical).
