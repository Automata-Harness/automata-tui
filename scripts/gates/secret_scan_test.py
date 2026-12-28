#!/usr/bin/env python3
"""Self-test for secret_scan: a planted token is reported without its value."""

from __future__ import annotations

import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import secret_scan


def main() -> int:
    token = "ghp_" + "A" * 36
    findings = secret_scan.scan_text(f"token = {token}\n")
    if not findings or token in str(findings):
        print("secret-scan self-test failed", file=sys.stderr)
        return 1
    if secret_scan.scan_text("ordinary text\n"):
        print("secret-scan self-test false positive", file=sys.stderr)
        return 1
    print("secret-scan self-test ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
