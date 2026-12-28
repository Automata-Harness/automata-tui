#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Self-test for owner approval semantics."""

from __future__ import annotations

import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import owner_approval


def main() -> int:
    approved: list[dict[str, object]] = [
        {"user": {"login": "flouffy0"}, "state": "APPROVED"}
    ]
    other: list[dict[str, object]] = [
        {"user": {"login": "maintainer"}, "state": "APPROVED"}
    ]
    changed: list[dict[str, object]] = approved + [
        {"user": {"login": "flouffy0"}, "state": "CHANGES_REQUESTED"}
    ]
    if not owner_approval.owner_approved(approved):
        print("owner-approval self-test: approval refused", file=sys.stderr)
        return 1
    if owner_approval.owner_approved(other) or owner_approval.owner_approved(changed):
        print(
            "owner-approval self-test: non-owner or later change accepted",
            file=sys.stderr,
        )
        return 1
    print("owner-approval self-test ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
