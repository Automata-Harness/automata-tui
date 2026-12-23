#!/usr/bin/env python3
"""Create or update repository labels from `.github/labels.yml` via gh."""

from __future__ import annotations

import argparse
import pathlib
import re
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]


def parse_labels(path: pathlib.Path) -> list[tuple[str, str, str]]:
    """Parse the label YAML subset this repository writes."""
    labels: list[tuple[str, str, str]] = []
    current: dict[str, str] = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        stripped = line.strip()
        if stripped.startswith("- name:"):
            if current:
                labels.append(
                    (
                        current["name"],
                        current.get("color", "ededed"),
                        current.get("description", ""),
                    )
                )
            current = {"name": stripped.split(":", 1)[1].strip()}
        elif stripped.startswith("color:"):
            current["color"] = stripped.split(":", 1)[1].strip()
        elif stripped.startswith("description:"):
            current["description"] = stripped.split(":", 1)[1].strip()
    if current:
        labels.append(
            (
                current["name"],
                current.get("color", "ededed"),
                current.get("description", ""),
            )
        )
    return labels


def main() -> int:
    """Synchronise labels or print the plan with --dry-run."""
    parser = argparse.ArgumentParser()
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()
    labels = parse_labels(ROOT / ".github/labels.yml")
    if not labels:
        print("sync-labels: no labels parsed", file=sys.stderr)
        return 2
    if args.dry_run:
        for name, color, description in labels:
            print(f"{name}\t{color}\t{description}")
        return 0
    gh = shutil.which("gh")
    if gh is None:
        print("sync-labels: gh missing", file=sys.stderr)
        return 2
    for name, color, description in labels:
        result = subprocess.run(
            [
                gh,
                "label",
                "create",
                name,
                "--color",
                color,
                "--description",
                description,
                "--force",
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        if result.returncode != 0:
            print(f"sync-labels: failed for {name}: {result.stderr}", file=sys.stderr)
            return 1
    print(f"sync-labels: {len(labels)} labels synchronised")
    return 0


if __name__ == "__main__":
    sys.exit(main())
