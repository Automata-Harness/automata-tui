#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Check Rust dependency hygiene: cargo-machete, cargo-deny and duplicates.

The workspace census intentionally declares a crate's planned dependencies
before the consuming item lands, so the current unused set is frozen in
``cargo-machete-baseline.json``. A new unused dependency or a missing baseline
entry is a violation. Dependency bans, licences and sources are checked by
cargo-deny; duplicate versions are reported.
"""

from __future__ import annotations

import json
import pathlib
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
BASELINE = ROOT / "scripts/gates/cargo-machete-baseline.json"


def run(argv: list[str]) -> subprocess.CompletedProcess[str]:
    """Run one cargo command in the repository root without raising."""
    return subprocess.run(argv, cwd=ROOT, capture_output=True, text=True, check=False)


def machete_problems() -> int:
    """Compare cargo machete unused dependencies with the frozen baseline."""
    result = run(["cargo", "machete", "--json"])
    if result.returncode not in (0, 1):
        print("rust-deps: cargo machete could not run", file=sys.stderr)
        print(result.stderr[-2000:], file=sys.stderr)
        return 1
    try:
        data = json.loads(result.stdout)
    except json.JSONDecodeError:
        print("rust-deps: cargo machete did not return JSON", file=sys.stderr)
        return 1
    baseline: dict[str, list[str]] = {}
    if BASELINE.is_file():
        stored = json.loads(BASELINE.read_text(encoding="utf-8"))
        baseline = {
            entry["package_name"]: entry["unused"] for entry in stored.get("crates", [])
        }
    problems = 0
    for entry in data.get("crates", []):
        package = entry["package_name"]
        allowed = set(baseline.get(package, []))
        for dep in entry.get("unused", []):
            if dep not in allowed:
                print(
                    f"rust-deps: {package} has unused dependency {dep}", file=sys.stderr
                )
                problems += 1
    return problems


def deny_problem() -> int:
    """Run cargo-deny bans/licenses/sources checks."""
    result = run(["cargo", "deny", "--offline", "check", "bans", "licenses", "sources"])
    if result.returncode == 0:
        return 0
    print(result.stdout[-4000:], file=sys.stderr)
    print(result.stderr[-4000:], file=sys.stderr)
    return 1


def duplicate_report() -> int:
    """Print the duplicate-version count and fail on a broken cargo tree."""
    result = run(
        [
            "cargo",
            "tree",
            "--duplicates",
            "--locked",
            "--offline",
            "--target",
            "x86_64-unknown-linux-gnu",
        ]
    )
    if result.returncode != 0:
        print(result.stderr[-2000:], file=sys.stderr)
        return 1
    versions = [
        line
        for line in result.stdout.splitlines()
        if line and not line.startswith((" ", "├", "└", "│", "─"))
    ]
    print(f"rust-deps: duplicate-version report lists {len(versions)} crate(s)")
    return 0


def main() -> int:
    """Run cargo machete, cargo deny and the duplicate report."""
    for tool in ("cargo", "cargo-machete", "cargo-deny"):
        if shutil.which(tool) is None:
            print(f"rust-deps: {tool} missing", file=sys.stderr)
            return 2
    problems = machete_problems() + deny_problem() + duplicate_report()
    if problems:
        return 1
    print("rust-deps: machete, deny bans/licenses/sources and duplicate report clean")
    return 0


if __name__ == "__main__":
    sys.exit(main())
