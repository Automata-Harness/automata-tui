#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Self-test for the PR branch linear-history check."""

from __future__ import annotations

import pathlib
import subprocess
import sys
import tempfile

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import check_linear_history


def git(cwd: str, *args: str) -> str:
    """Run one git command and return stdout."""
    return subprocess.run(
        ["git", *args],
        cwd=cwd,
        check=True,
        capture_output=True,
        text=True,
    ).stdout.strip()


def main() -> int:
    """Build a linear and a merged branch and compare the check."""
    with tempfile.TemporaryDirectory() as temp:
        git(temp, "init", "-q", "-b", "dev")
        git(temp, "config", "user.email", "test@example.com")
        git(temp, "config", "user.name", "Test")
        (pathlib.Path(temp) / "base.txt").write_text("base\n", encoding="utf-8")
        git(temp, "add", "base.txt")
        git(temp, "commit", "-q", "-m", "chore: base")
        base = git(temp, "rev-parse", "HEAD")
        git(temp, "checkout", "-q", "-b", "feature")
        (pathlib.Path(temp) / "feature.txt").write_text("feature\n", encoding="utf-8")
        git(temp, "add", "feature.txt")
        git(temp, "commit", "-q", "-m", "feat: feature")
        linear = git(temp, "rev-parse", "HEAD")
        if check_linear_history.merge_commits(base, linear, cwd=temp):
            print("linear-history self-test: linear branch rejected", file=sys.stderr)
            return 1
        git(temp, "checkout", "-q", "dev")
        (pathlib.Path(temp) / "dev.txt").write_text("dev\n", encoding="utf-8")
        git(temp, "add", "dev.txt")
        git(temp, "commit", "-q", "-m", "feat: dev")
        git(temp, "checkout", "-q", "feature")
        git(temp, "merge", "-q", "--no-ff", "dev", "-m", "merge dev")
        merged = git(temp, "rev-parse", "HEAD")
        commits = check_linear_history.merge_commits(base, merged, cwd=temp)
        if len(commits) != 1:
            print(
                f"linear-history self-test: merge commit missed: {commits}",
                file=sys.stderr,
            )
            return 1
    print("linear-history self-test ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
