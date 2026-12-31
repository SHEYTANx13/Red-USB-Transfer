#!/usr/bin/env python3
"""Generate a minimal CycloneDX 1.5 JSON SBOM from a Cargo.lock.

Deliberately dependency-free (runs on the CI runner's stock Python) and
deterministic: packages are emitted in lockfile order with exact versions.
"""
import json
import sys
from pathlib import Path


def parse_cargo_lock(path: Path):
    packages = []
    current = None
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if line == "[[package]]":
            if current:
                packages.append(current)
            current = {}
        elif current is not None and "=" in line:
            key, _, value = line.partition("=")
            key = key.strip()
            value = value.strip().strip('"')
            if key in ("name", "version", "source"):
                current[key] = value
    if current:
        packages.append(current)
    return packages


def main() -> int:
    if len(sys.argv) != 3:
        print("usage: sbom-cargo.py <Cargo.lock> <output.json>", file=sys.stderr)
        return 2
    lock, out = Path(sys.argv[1]), Path(sys.argv[2])
    pkgs = [p for p in parse_cargo_lock(lock) if "name" in p and "version" in p]
    components = []
    for p in pkgs:
        comp = {
            "type": "library",
            "name": p["name"],
            "version": p["version"],
            "bom-ref": f"cargo:{p['name']}@{p['version']}",
        }
        src = p.get("source", "")
        if "registry.crates.io" in src or src.startswith("registry+"):
            comp["purl"] = f"pkg:cargo/{p['name']}@{p['version']}"
        components.append(comp)

    doc = {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "name": "rusbt-engine",
                "bom-ref": "cargo:rusbt-engine",
            },
            "properties": [
                {"name": "rusbt:sbom-source", "value": str(lock)},
            ],
        },
        "components": components,
    }
    out.write_text(json.dumps(doc, indent=2) + "\n", encoding="utf-8")
    print(f"sbom-cargo: {len(components)} packages -> {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
