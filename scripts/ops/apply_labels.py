#!/usr/bin/env python3
"""Apply `.github/labeler.yml` path rules to a pull request via gh."""

from __future__ import annotations

import fnmatch
import os
import pathlib
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]


def parse_labeler(path: pathlib.Path) -> dict[str, list[str]]:
    """Parse the label-to-glob mapping in labeler.yml."""
    rules: dict[str, list[str]] = {}
    current = ""
    for raw in path.read_text(encoding="utf-8").splitlines():
        if not raw.strip():
            continue
        if not raw.startswith(" "):
            current = raw.split(":", 1)[0].strip()
            rules[current] = []
        else:
            pattern = raw.strip().lstrip("-").strip().strip('"').strip("'")
            if current and pattern:
                rules[current].append(pattern)
    return rules


def matched_labels(rules: dict[str, list[str]], files: list[str]) -> list[str]:
    """Return the sorted labels whose globs match any changed path."""
    matched = []
    for label, patterns in sorted(rules.items()):
        if any(
            fnmatch.fnmatch(name, pattern)
            or name.startswith(pattern.rstrip("*").rstrip("/"))
            for pattern in patterns
            for name in files
        ):
            matched.append(label)
    return matched


def main() -> int:
    """Apply labels to the pull request named by the Actions environment."""
    rules = parse_labeler(ROOT / ".github/labeler.yml")
    base = os.environ.get("BASE_SHA", "")
    head = os.environ.get("HEAD_SHA", "HEAD")
    if base:
        changed = subprocess.run(
            ["git", "diff", "--name-only", f"{base}...{head}"],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
        files = changed.stdout.splitlines() if changed.returncode == 0 else []
    else:
        files = []
    labels = matched_labels(rules, files)
    if not labels:
        print("apply-labels: no path labels matched")
        return 0
    if os.environ.get("DRY_RUN") == "1":
        print("\n".join(labels))
        return 0
    gh = shutil.which("gh")
    number = os.environ.get("PR_NUMBER", "")
    if gh is None or not number:
        print("apply-labels: gh or PR_NUMBER missing", file=sys.stderr)
        return 2
    cmd = [gh, "pr", "edit", number]
    for label in labels:
        cmd.extend(["--add-label", label])
    result = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, check=False)
    if result.returncode != 0:
        print(f"apply-labels: {result.stderr}", file=sys.stderr)
        return 1
    print(f"apply-labels: applied {', '.join(labels)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
