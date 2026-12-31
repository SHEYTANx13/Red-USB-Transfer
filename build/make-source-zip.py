#!/usr/bin/env python3
"""Deterministic source-archive builder (brief §17.9/§19).

Produces <out>/RUSBT-source-win-x64.zip containing exactly one top-level
directory `RUSBT/`, sorted entries, normalized timestamps, maximum
practical deflate compression. Excludes build outputs, caches, toolchains,
logs, and editor noise — source-only.
"""
import sys
import zipfile
from pathlib import Path

EXCLUDE_DIRS = {
    "target", "node_modules", "bin", "dist-assets", "coverage",
    ".git", ".idea", ".vscode", "__pycache__", "rusbt-data", "logs",
}
EXCLUDE_FILES_SUFFIX = (".log", ".tmp", ".test", ".exe", ".out", ".zip")
EXCLUDE_DIST = {"index.html"}  # frontend/dist build output; .gitkeep stays


def excluded(rel: Path) -> bool:
    parts = rel.parts
    if not parts or parts[0] == "RUSBT":
        parts = parts[1:]
    if any(p in EXCLUDE_DIRS for p in parts):
        return True
    name = rel.name
    if name.endswith(EXCLUDE_FILES_SUFFIX):
        return True
    # frontend/dist: only .gitkeep ships (build output belongs to CI)
    if len(parts) >= 2 and parts[0] == "frontend" and parts[1] == "dist":
        return name != ".gitkeep"
    return False


def main() -> int:
    if len(sys.argv) != 3:
        print("usage: make-source-zip.py <RUSBT-root> <output-dir>", file=sys.stderr)
        return 2
    root = Path(sys.argv[1]).resolve()
    out_dir = Path(sys.argv[2])
    out_dir.mkdir(parents=True, exist_ok=True)
    out = out_dir / "RUSBT-source-win-x64.zip"

    files = sorted(
        p.relative_to(root.parent)
        for p in root.rglob("*")
        if p.is_file() and not excluded(p.relative_to(root.parent))
    )
    if not any(str(f).startswith("RUSBT/") for f in files):
        print("error: root must be named RUSBT", file=sys.stderr)
        return 2

    with zipfile.ZipFile(out, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        for rel in files:
            zi = zipfile.ZipInfo(str(rel), date_time=(2026, 12, 31, 0, 0, 0))
            zi.compress_type = zipfile.ZIP_DEFLATED
            zi.external_attr = 0o644 << 16
            zf.writestr(zi, (root.parent / rel).read_bytes())

    raw = sum((root.parent / f).stat().st_size for f in files)
    packed = out.stat().st_size
    print(f"packed {len(files)} files -> {out}")
    print(f"size {packed} bytes, raw {raw} bytes, ratio {raw / packed:.2f}x")
    return 0


if __name__ == "__main__":
    sys.exit(main())
