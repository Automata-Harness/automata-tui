#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Custom required check: main requires an approval from the owner account."""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import shutil
import subprocess
import sys

OWNER = "flouffy0"


def owner_approved(reviews: list[dict[str, object]], owner: str = OWNER) -> bool:
    """Return whether the latest non-COMMENTED review by owner is APPROVED."""
    latest: str | None = None
    for review in reviews:
        user = review.get("user") or {}
        login = user.get("login") if isinstance(user, dict) else None
        if login != owner:
            continue
        state = str(review.get("state", "")).upper()
        if state in {"APPROVED", "CHANGES_REQUESTED", "DISMISSED"}:
            latest = state
    return latest == "APPROVED"


def main() -> int:
    """Evaluate owner approval from an API fixture or live pull request."""
    parser = argparse.ArgumentParser()
    parser.add_argument("--fixture", type=pathlib.Path)
    parser.add_argument("--owner", default=OWNER)
    args = parser.parse_args()
    if args.fixture:
        reviews = json.loads(args.fixture.read_text(encoding="utf-8"))
    else:
        repo = os.environ.get("GITHUB_REPOSITORY", "")
        number = os.environ.get("PR_NUMBER", "")
        if not repo or not number:
            print(
                "owner-approval: GITHUB_REPOSITORY or PR_NUMBER missing",
                file=sys.stderr,
            )
            return 2
        gh = shutil.which("gh")
        if gh is None:
            print("owner-approval: gh missing", file=sys.stderr)
            return 2
        result = subprocess.run(
            [gh, "api", f"repos/{repo}/pulls/{number}/reviews"],
            capture_output=True,
            text=True,
            check=False,
        )
        if result.returncode != 0:
            print(f"owner-approval: {result.stderr}", file=sys.stderr)
            return 2
        reviews = json.loads(result.stdout)
    if not owner_approved(reviews, args.owner):
        print(
            f"owner-approval: an APPROVED review from {args.owner} is required",
            file=sys.stderr,
        )
        return 1
    print(f"owner-approval: {args.owner} approved")
    return 0


if __name__ == "__main__":
    sys.exit(main())
