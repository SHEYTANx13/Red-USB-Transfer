#!/usr/bin/env python3
"""Generate deterministic stress fixtures (no sensitive data).

Usage: gen-files.py <out-dir>
Creates:
  big-1gib.bin          1 GiB pseudo-random file (>4GiB variant: --size 5GiB)
  many-small/           10,000 files of mixed sizes (0 B - 64 KiB)
  unicode-deep/         deep paths with Unicode names and spaces
  empty/                empty files only
"""
import os
import sys

MIB = 1024 * 1024


def xorshift_bytes(n: int, seed: int = 0x52555342) -> bytes:
    out = bytearray(n)
    state = seed
    block = 1 << 20
    for off in range(0, n, block):
        chunk = out[off:off + block]
        for i in range(len(chunk)):
            state ^= (state << 13) & 0xFFFFFFFFFFFFFFFF
            state ^= state >> 7
            state ^= (state << 17) & 0xFFFFFFFFFFFFFFFF
            chunk[i] = state & 0xFF
        out[off:off + block] = chunk
    return bytes(out)


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: gen-files.py <out-dir>", file=sys.stderr)
        return 2
    root = sys.argv[1]
    os.makedirs(root, exist_ok=True)

    with open(os.path.join(root, "big-1gib.bin"), "wb") as f:
        for _ in range(1024):
            f.write(xorshift_bytes(1 * MIB))

    small = os.path.join(root, "many-small")
    os.makedirs(small, exist_ok=True)
    for i in range(10_000):
        size = 0 if i % 1000 == 0 else (i * 37) % (64 * 1024)
        with open(os.path.join(small, f"f{i:05d}.bin"), "wb") as f:
            f.write(xorshift_bytes(size, seed=i + 1) if size else b"")

    uni = os.path.join(root, "unicode-deep")
    deep = os.path.join(uni, *(["répertoire %d — 📁" % i for i in range(12)]))
    os.makedirs(deep, exist_ok=True)
    with open(os.path.join(deep, "национальный файл 📄.txt"), "w", encoding="utf-8") as f:
        f.write("unicode deep path fixture")
    with open(os.path.join(uni, "Résumé 📄.txt"), "w", encoding="utf-8") as f:
        f.write("unicode shallow fixture")

    empty = os.path.join(root, "empty")
    os.makedirs(empty, exist_ok=True)
    for i in range(50):
        open(os.path.join(empty, f"e{i}.bin"), "wb").close()

    print(f"fixtures written to {root}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
