#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Table test for the tracked-runtime-state predicate in hygiene.py.

A tracked `.automata` runtime path is state the repository must never carry,
and a tracked config or vault note is legitimate. Both directions are asserted
so the predicate can neither miss a state path nor refuse a config file.

Usage
    python3 scripts/ci/hygiene_test.py

Exit codes
    0  every case agrees with the table
    1  a case disagreed
"""

from __future__ import annotations

import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import hygiene as gate

REJECTED = (
    ".automata/state/todo.json",
    ".automata/sessions/sess_01/todo.json",
    ".automata/index/graph.json",
    ".automata/http/artifact",
    ".automata/checkpoints/ckpt",
    ".automata/worktrees/item/.git",
    ".automata/cache/entry",
    ".automata/knowledge/index.sqlite",
    ".automata/vault/.automata-vault.lock",
    ".automata/.config.lock",
    ".automata/credentials.toml",
    ".automata/trust.toml",
)
ACCEPTED = (
    ".automata/config.toml",
    ".automata/permissions.toml",
    ".automata/projects.toml",
    ".automata/projects/automata-tui.toml",
    ".automata/.gitignore",
    ".automata/todo/INDEX.md",
    ".automata/todo/M1-runtime-state-hygiene.md",
    ".automata/vault/internal/harness-observations.md",
    "scripts/ci/hygiene.py",
    ".gitignore",
)


def main() -> int:
    """Assert every table row against the predicate."""
    failures = 0
    for rel in REJECTED:
        if not gate.runtime_state_problem(rel):
            print(f"hygiene_test: accepted runtime state: {rel}", file=sys.stderr)
            failures += 1
    for rel in ACCEPTED:
        if gate.runtime_state_problem(rel):
            print(f"hygiene_test: rejected config path: {rel}", file=sys.stderr)
            failures += 1
    if failures:
        return 1
    print(f"hygiene_test: {len(REJECTED) + len(ACCEPTED)} cases agree")
    return 0


if __name__ == "__main__":
    sys.exit(main())
