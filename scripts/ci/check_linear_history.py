#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Fail when a pull request branch contains merge commits."""

from __future__ import annotations

import os
import subprocess
import sys


def merge_commits(base: str, head: str, cwd: str | None = None) -> list[str]:
    """Return merge commit ids between the merge base and head."""
    merge_base = subprocess.run(
        ["git", "merge-base", base, head],
        cwd=cwd,
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()
    if not merge_base:
        return []
    result = subprocess.run(
        ["git", "rev-list", "--merges", f"{merge_base}..{head}"],
        cwd=cwd,
        capture_output=True,
        text=True,
        check=True,
    )
    return [line.strip() for line in result.stdout.splitlines() if line.strip()]


def main() -> int:
    """Validate the current pull request branch from the environment."""
    event = os.environ.get("GITHUB_EVENT_NAME", "")
    if event and event != "pull_request":
        print(f"linear-history: skipped non-PR event {event}")
        return 0
    base = os.environ.get("BASE_SHA", "")
    head = os.environ.get("HEAD_SHA", "")
    if not base or not head:
        print("linear-history: BASE_SHA/HEAD_SHA missing", file=sys.stderr)
        return 2
    try:
        commits = merge_commits(base, head)
    except subprocess.CalledProcessError as error:
        print(f"linear-history: git failed: {error.stderr.strip()}", file=sys.stderr)
        return 2
    if commits:
        print(
            "linear-history: PR branch contains merge commits; rebase on the base branch:",
            file=sys.stderr,
        )
        for sha in commits:
            print(f"  {sha}", file=sys.stderr)
        return 1
    print("linear-history: PR branch is linear")
    return 0


if __name__ == "__main__":
    sys.exit(main())
