#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-NC-SA-4.0
"""Validate product-version mirrors against the canonical Cargo package."""

import argparse
import json
from pathlib import Path
import re
import subprocess
import tomllib


ROOT = Path(__file__).resolve().parents[1]


def read_toml(path):
    with path.open("rb") as handle:
        return tomllib.load(handle)


def check(label, actual, expected):
    if actual != expected:
        raise SystemExit(f"{label}: expected {expected!r}, got {actual!r}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", type=Path,
                        help="also check --version on all built Rust binaries")
    args = parser.parse_args()
    package = read_toml(ROOT / "Cargo.toml")["package"]
    version = package["version"]
    # Cargo is the product release authority; lockfile copies and the bundled
    # Go driver's reported vendor version must agree. Independent dependency
    # versions, protocol formats and preserved historical evidence are excluded.
    for lock_name in ("Cargo.lock", "fuzz/Cargo.lock"):
        packages = read_toml(ROOT / lock_name)["package"]
        own = [p["version"] for p in packages if p["name"] == package["name"]]
        check(lock_name, own, [version])

    readme = (ROOT / "README.md").read_text()
    match = re.search(r"\*\*Current source version: `([^`]+)`\.\*\*", readme)
    check("README source version", match.group(1) if match else None, version)

    driver = (ROOT / "deploy/kubernetes/csi/main.go").read_text()
    match = re.search(r'^const driverVersion = "([^"]+)"$', driver, re.MULTILINE)
    check("CSI product version", match.group(1) if match else None, version)

    for path in sorted((ROOT / "docs/man").glob("*.1")):
        match = re.search(r'^\.TH .+ "Kagi ([^"]+)" ', path.read_text(), re.MULTILINE)
        check(str(path.relative_to(ROOT)), match.group(1) if match else None, version)

    if args.bin_dir is not None:
        # Cargo metadata also discovers auto-declared binaries such as kagi-run.
        metadata = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
            cwd=ROOT, text=True))
        project = next(p for p in metadata["packages"] if p["name"] == package["name"])
        check("Cargo metadata", project["version"], version)
        bin_dir = args.bin_dir.resolve()
        for target in project["targets"]:
            if "bin" not in target["kind"]:
                continue
            name = target["name"]
            reported = subprocess.check_output([str(bin_dir / name), "--version"],
                                               text=True).strip()
            check(name, reported, f"{name} {version}")
    print(f"Kagi product version consistent: {version}")


if __name__ == "__main__":
    main()
