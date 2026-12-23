#!/usr/bin/env python3
"""Check PR titles and commits with the repository Angular checker and DCO."""

from __future__ import annotations

import os
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
CHECKER = ROOT / "scripts" / "check-commit-msg"
EXPECTED_RANGE_FIELDS = 2
EXIT_CANNOT_RUN = 2


def run_checker(message: str, *flags: str) -> subprocess.CompletedProcess[str]:
    """Run the repository commit checker over one message."""
    return subprocess.run(
        [sys.executable, str(CHECKER), "--stdin", *flags],
        input=message,
        capture_output=True,
        text=True,
        check=False,
    )


def check_commits(base: str, head: str) -> int:
    """Check every commit message in the range and its DCO trailer."""
    log = subprocess.run(
        ["git", "log", "--format=%H%x00%B%x00", f"{base}..{head}"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    if log.returncode != 0:
        print(f"cannot read commit range: {log.stderr}", file=sys.stderr)
        return 2
    fields = log.stdout.split("\x00")
    checked = 0
    for index in range(0, len(fields) - 1, EXPECTED_RANGE_FIELDS):
        sha = fields[index].strip()
        body = fields[index + 1]
        if not sha:
            continue
        result = run_checker(body, "--require-signoff")
        if result.returncode == EXIT_CANNOT_RUN:
            print(f"checker cannot run on {sha[:8]}:\n{result.stderr}", file=sys.stderr)
            return 2
        if result.returncode != 0:
            print(f"commit {sha[:8]} refused:\n{result.stderr}", file=sys.stderr)
            return 1
        checked += 1
    print(f"checked {checked} commit message(s)")
    return 0


def main() -> int:
    """Validate PR title and commit range from the CI environment."""
    event = os.environ.get("GITHUB_EVENT_NAME", "")
    if event == "merge_group":
        print("merge_group: commit checks already enforced on the PR")
        return 0
    title = os.environ.get("PR_TITLE", "")
    if title:
        result = run_checker(title, "--subject-only")
        if result.returncode != 0:
            print("PR title refused:\n" + result.stderr, file=sys.stderr)
            return 1
    base = os.environ.get("BASE_SHA", "")
    head = os.environ.get("HEAD_SHA", "HEAD")
    if base:
        return check_commits(base, head)
    if not title:
        print(
            "no PR title or BASE_SHA provided; use local scripts/check-commit-msg",
            file=sys.stderr,
        )
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
