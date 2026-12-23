#!/usr/bin/env python3
"""Self-test for check_ci_config: negative fixtures must fail."""

from __future__ import annotations

import pathlib
import sys
import tempfile

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import check_ci_config as gate

CLEAN = """name: CI
on:
  pull_request:
    branches: [dev, main]
  merge_group:
    branches: [dev, main]
  push:
    branches: [dev]
permissions:
  contents: read
jobs:
  metadata:
    runs-on: ubuntu-24.04
    timeout-minutes: 5
    steps:
      - uses: actions/checkout@11d5960a326750d5838078e36cf38b85af677262
      - run: python3 scripts/ci/check_commits.py
  hygiene:
    runs-on: ubuntu-24.04
    timeout-minutes: 5
    steps:
      - run: python3 scripts/ci/hygiene.py
  config:
    runs-on: ubuntu-24.04
    timeout-minutes: 5
    steps:
      - run: bash scripts/gates/config.sh
  gates:
    runs-on: ubuntu-24.04
    timeout-minutes: 45
    steps:
      - run: bash scripts/ci/gates.sh
  ci-required:
    if: always()
    needs: [metadata, hygiene, config, gates]
    runs-on: ubuntu-24.04
    timeout-minutes: 5
    steps:
      - run: python3 -c "print('ok')"
"""

GROUPS = """required_check = "ci-required"
workflow = ".github/workflows/ci.yml"
[[job]]
name = "metadata"
command = "python3 scripts/ci/check_commits.py"
[[job]]
name = "hygiene"
command = "python3 scripts/ci/hygiene.py"
[[job]]
name = "config"
command = "bash scripts/gates/config.sh"
[[job]]
name = "gates"
command = "bash scripts/ci/gates.sh"
"""

LABELS = """- name: bug
  color: d73a4a
  description: defect
- name: security
  color: b60205
  description: security
- name: dependencies
  color: 0366d6
  description: deps
- name: breaking-change
  color: e99695
  description: breaking
- name: area/base
  color: 1d76db
  description: area
- name: priority/1
  color: 0e8a16
  description: priority
- name: status/needs-triage
  color: fbca04
  description: status
- name: size/S
  color: c5def5
  description: size
"""


def fixture(root: pathlib.Path, workflow: str = CLEAN) -> None:
    """Create a minimal repository fixture accepted by the checker."""
    (root / ".github/workflows").mkdir(parents=True, exist_ok=True)
    (root / "scripts/ci").mkdir(parents=True, exist_ok=True)
    (root / "scripts/gates").mkdir(parents=True, exist_ok=True)
    (root / ".github/workflows/ci.yml").write_text(workflow, encoding="utf-8")
    (root / ".github/labels.yml").write_text(LABELS, encoding="utf-8")
    (root / ".github/CODEOWNERS").write_text(
        "* @Automata-Harness/owners\n", encoding="utf-8"
    )
    (root / "scripts/gates/groups.toml").write_text(GROUPS, encoding="utf-8")
    (root / "scripts/ci/check_commits.py").write_text("", encoding="utf-8")
    (root / "scripts/ci/hygiene.py").write_text("", encoding="utf-8")
    (root / "scripts/ci/gates.sh").write_text("", encoding="utf-8")
    (root / "scripts/gates/config.sh").write_text("", encoding="utf-8")


def main() -> int:
    """Run positive and negative fixtures."""
    with tempfile.TemporaryDirectory() as tmp:
        clean = pathlib.Path(tmp) / "clean"
        fixture(clean)
        if gate.check_repo(clean):
            print("self-test failed: clean fixture refused", file=sys.stderr)
            return 1
        cases = {
            "unpinned": CLEAN.replace(
                "actions/checkout@11d5960a326750d5838078e36cf38b85af677262",
                "actions/checkout@v4",
            ),
            "target": CLEAN.replace("pull_request:", "pull_request_target:", 1),
            "timeout": CLEAN.replace("timeout-minutes: 5", "timeout-minutes: 0", 1),
            "skip": CLEAN.replace(
                "run: bash scripts/ci/gates.sh",
                "run: bash scripts/ci/gates.sh\n        continue-on-error: true",
            ),
        }
        for name, text in cases.items():
            root = pathlib.Path(tmp) / name
            fixture(root, text)
            if not gate.check_repo(root):
                print(f"self-test failed: {name} fixture accepted", file=sys.stderr)
                return 1
    print("check_ci_config self-test ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
