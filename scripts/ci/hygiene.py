#!/usr/bin/env python3
"""Reject tracked binary artifacts, oversized files and conflict markers."""

from __future__ import annotations

import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
MAX_BYTES = 2_000_000
BINARY_SCAN_LIMIT = 2_000_000
ALLOW_LARGE_PREFIXES = (".staging/", "fixtures/large/")
RUNTIME_STATE_DIRS = (
    "state/",
    "sessions/",
    "index/",
    "http/",
    "checkpoints/",
    "worktrees/",
    "cache/",
    "knowledge/",
)
RUNTIME_STATE_FILES = ("credentials.toml", "trust.toml")


def fail(message: str) -> int:
    """Print one hygiene violation."""
    print(f"hygiene: {message}", file=sys.stderr)
    return 1


def read_tracked() -> list[str]:
    """List tracked paths, failing cannot-run on a git error."""
    result = subprocess.run(
        ["git", "ls-files", "-z"], cwd=ROOT, capture_output=True, check=False
    )
    if result.returncode != 0:
        raise SystemExit(2)
    return [part for part in result.stdout.decode().split("\0") if part]


def binary_problem(rel: str, size: int) -> bool:
    """Whether a tracked path is a forbidden binary artifact."""
    if rel.startswith("target/") or "/target/" in rel:
        return True
    if rel.endswith(".wasm"):
        # Only the checked-in WASM guest fixtures of automata-wasm are data; a
        # built web bundle or any other compiled module is generated output.
        return not rel.startswith("crates/automata-wasm/tests/fixtures/")
    if rel.endswith((".so", ".dylib", ".dll", ".exe", ".a", ".o", ".rlib", ".rmeta")):
        return True
    if not size or size >= BINARY_SCAN_LIMIT:
        return False
    path = ROOT / rel
    if not path.is_file():
        return False
    data = path.read_bytes()
    return (
        b"\x00" in data
        and not rel.endswith(".png")
        and (data.startswith(b"\x7fELF") or rel.startswith("plugins/"))
    )


def runtime_state_problem(rel: str) -> bool:
    """Whether a tracked `.automata` path is runtime state that must stay untracked."""
    if not rel.startswith(".automata/"):
        return False
    rest = rel[len(".automata/") :]
    return (
        rest.startswith(RUNTIME_STATE_DIRS)
        or rest.endswith(".lock")
        or rest in RUNTIME_STATE_FILES
    )


def main() -> int:
    """Run the repository hygiene checks."""
    problems = 0
    for rel in read_tracked():
        path = ROOT / rel
        if not path.is_file():
            continue
        size = path.stat().st_size
        if size > MAX_BYTES and not rel.startswith(ALLOW_LARGE_PREFIXES):
            problems += fail(f"tracked file exceeds {MAX_BYTES} bytes: {rel}")
        if binary_problem(rel, size):
            problems += fail(f"forbidden tracked binary: {rel}")
        if runtime_state_problem(rel):
            problems += fail(f"tracked runtime state: {rel}")
        if rel.endswith((".md", ".toml", ".rs", ".py", ".sh", ".yml", ".yaml")):
            try:
                text = path.read_text(encoding="utf-8")
            except UnicodeDecodeError:
                problems += fail(f"tracked text file is not UTF-8: {rel}")
                continue
            if re.search(r"^(?:<{7}|={7}|>{7})(?: |$)", text, re.MULTILINE):
                problems += fail(f"conflict marker in {rel}")
    if problems:
        return 1
    print("hygiene: tracked files clean")
    return 0


if __name__ == "__main__":
    sys.exit(main())
