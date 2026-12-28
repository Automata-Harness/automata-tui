#!/usr/bin/env python3
"""Scan tracked files for secret-shaped tokens without printing the secret."""

from __future__ import annotations

import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
PATTERNS = [
    ("private-key", re.compile(r"-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----")),
    ("github-token", re.compile(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{30,}\b")),
    ("github-pat", re.compile(r"\bgithub_pat_[A-Za-z0-9_]{40,}\b")),
    ("aws-key", re.compile(r"\bAKIA[0-9A-Z]{16}\b")),
    ("api-key", re.compile(r"\b(?:sk|pk)-(?:live|test)?-?[A-Za-z0-9]{24,}\b")),
]
SKIP_SUFFIXES = (".lock", ".svg", ".png", ".wasm")


def tracked_files(root: pathlib.Path) -> list[str]:
    """List tracked files."""
    result = subprocess.run(
        ["git", "ls-files", "-z"], cwd=root, capture_output=True, check=False
    )
    if result.returncode != 0:
        raise SystemExit(2)
    return [item for item in result.stdout.decode().split("\0") if item]


def scan_text(text: str) -> list[tuple[str, int]]:
    """Return (rule, line) findings without the matched value."""
    findings: list[tuple[str, int]] = []
    for number, line in enumerate(text.splitlines(), start=1):
        for name, pattern in PATTERNS:
            if pattern.search(line):
                findings.append((name, number))
    return findings


def scan(root: pathlib.Path) -> list[str]:
    """Scan all tracked text files under root."""
    problems: list[str] = []
    for rel in tracked_files(root):
        if rel.endswith(SKIP_SUFFIXES) or rel == "scripts/gates/secret_scan.py":
            continue
        path = root / rel
        if not path.is_file() or path.stat().st_size > 2_000_000:
            continue
        data = path.read_bytes()
        if b"\x00" in data:
            continue
        for rule, line in scan_text(data.decode("utf-8", errors="replace")):
            problems.append(f"{rel}:{line}: possible {rule} (value withheld)")
    return problems


def main() -> int:
    """Run the secret scan."""
    problems = scan(ROOT)
    if problems:
        for problem in problems:
            print(f"secret-scan: {problem}", file=sys.stderr)
        return 1
    print("secret-scan: tracked files clean")
    return 0


if __name__ == "__main__":
    sys.exit(main())
