RUSBT — Red USB Transfer (portable, Windows x64)
=================================================

Contents:
  RUSBT.exe          Desktop application (Go + Wails v3, embedded frontend)
  rusbt-engine.exe   Transfer engine (Rust; launched automatically by RUSBT.exe)
  VERSION.json       Build metadata with SHA-256 hashes of both executables
  LICENSE            MIT license
  README.txt         This file

Requirements:
  * Windows 11 x64.
  * Microsoft Edge WebView2 runtime (preinstalled on current Windows 11).
    RUSBT detects its absence and shows the official installation path;
    the runtime is NOT bundled in this archive.
  * A supported direct USB link between two PCs (Windows 11 USB4 inter-domain
    networking with a certified USB4 cable, or a verified Thunderbolt 3
    bridge). Ordinary USB-C/USB-B cables cannot connect two PCs.

Data locations:
  Settings, pairing keys (DPAPI-protected), and logs are kept per-user under
  %LocalAppData%\RUSBT\. Run `RUSBT.exe --portable` to keep data beside the
  executable instead.

The engine is verified by the application against a SHA-256 pinned at build
time (VERSION.json records both hashes). Do not replace either executable.
