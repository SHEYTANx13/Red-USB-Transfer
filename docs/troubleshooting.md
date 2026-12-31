# Troubleshooting

Problem → diagnosis → fix. RUSBT never changes network settings, firewall
policy, or drivers by itself; every fix below is something a user chooses
to do.

## No USB4NET adapter appears
**Diagnose**: confirm both PCs have USB4/TB3 controllers on the ports used,
a certified USB4 cable, current Windows updates, and no MDM policy blocking
the `USB4\USB4NET` compatible ID. Check Device Manager and Settings >
Bluetooth & devices > USB4 Hubs and Devices. RUSBT's Diagnostics panel
shows every detected adapter with rejection reasons.
**Fix**: try another certified cable/port; install OEM chipset/USB4
firmware updates via OEM channels. Never install a custom USB4 driver.

## Adapter appears but the peer is unreachable
**Diagnose**: Diagnostics shows interface state + link-local address;
check both machines see the adapter and the address, and that Windows
Firewall didn't silently block the first-run listener consent.
**Fix**: replug the cable (state machine returns to LINK_READY and
rediscovers); if firewall consent was denied, allow RUSBT.exe for private
networks or run the built-in diagnostics to see the exact bind address.
RUSBT never disables the firewall or flips the network profile to Private.

## Transfer would use Wi-Fi/Ethernet
**Diagnose**: RUSBT binds every socket to the selected USB4NET address, so
this happens only if no USB4 link exists while a hostname-based fallback
exists — which RUSBT refuses to do.
**Fix**: none needed; RUSBT shows "No supported direct USB link found"
instead of silently rerouting. Verify the cable per the compatibility
checklist.

## Link drops mid-transfer
**Diagnose**: state → INTERRUPTED; the queue shows the checkpointed file.
**Fix**: replug; the same paired peer re-authenticates and resumes at the
verified chunk boundary. The destination file stays untouched (staging
name) until the transfer completes.

## Slow despite a healthy link
**Diagnose**: compare `--benchmark hash` and `--benchmark disk` outputs
with the observed transfer rate; check for antivirus scanning, competing
disk load, and thermals. Never assume the cable's advertised rate.
**Fix**: try a different chunk size (1/4/8/16 MiB), close competing disk
workloads, use sequential large-file transfers first (RUSBT already does),
and rerun; one variable at a time.

## Memory grows with many files
**Diagnose**: manifests stay engine-side and stream; queues and channels
are bounded by design.
**Fix**: if reproducible, file an issue with the soak test conditions
(tests/stress fixture generator included).

## Destination disk fills
**Diagnose**: free space is checked before each file and write errors are
handled; the job reports the exact remaining bytes.
**Fix**: free space or choose another destination; existing files are never
touched by the failed job.

## Hash mismatch reported
**Diagnose**: the engine quarantines only its own staging file and reports
the file id; the causes are source mutation, in-flight corruption, or a
write failure — the error text distinguishes them.
**Fix**: revalidate the source and retry the file; nothing partial is ever
presented as complete.

## Existing destination collision
**Diagnose**: case-insensitive collision detection runs before writing.
**Fix**: apply Skip/Rename, or Replace after explicit confirmation
(settings define the default policy; Replace always requires a user action).

## RUSBT.exe won't start on a clean machine
**Diagnose**: the most common cause is a missing WebView2 runtime — the app
shows the detection result and the official installation path.
**Fix**: install the Microsoft Edge WebView2 Runtime (Evergreen) from
Microsoft's distribution page and start again.

## CI passes but the app misbehaves on Windows 11
**Diagnose**: hosted runners are Windows Server, not Windows 11 client
hardware — no USB4, different firewall, different WebView2 state.
**Fix**: run the clean-machine smoke checklist (install, start/stop, pair,
copy, resume, removal) plus the physical two-PC gates in
docs/testing-matrix.md before trusting the build.
