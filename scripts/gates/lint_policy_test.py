#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Self-test for the lint suppression ratchet."""

from __future__ import annotations

import pathlib
import sys
import tempfile

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import lint_policy


def write(root: pathlib.Path, name: str, text: str) -> None:
    """Write one source file under the temporary root."""
    path = root / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def main() -> int:
    """Run the scan and ratchet cases."""
    with tempfile.TemporaryDirectory() as directory:
        root = pathlib.Path(directory)
        write(root, "src/lib.rs", "pub fn ok() -> bool { true }\n")
        clean = lint_policy.scan(root, {"target", ".git"})
        if clean or lint_policy.problems(clean, {}):
            print("lint-policy self-test: clean file flagged", file=sys.stderr)
            return 1
        write(
            root,
            "src/lib.rs",
            "#[allow(clippy::too_many_lines)]\npub fn a() {}\n",
        )
        one = lint_policy.scan(root, {"target", ".git"})
        baseline = {"src/lib.rs": {"too_many_lines": 1}}
        if lint_policy.problems(one, baseline):
            print("lint-policy self-test: baseline rejected", file=sys.stderr)
            return 1
        write(
            root,
            "src/lib.rs",
            "#[allow(clippy::too_many_lines)]\npub fn a() {}\n"
            "#[allow(clippy::too_many_lines)]\npub fn b() {}\n",
        )
        two = lint_policy.scan(root, {"target", ".git"})
        if not lint_policy.problems(two, baseline):
            print("lint-policy self-test: second allow accepted", file=sys.stderr)
            return 1
        write(root, "src/lib.rs", "#![allow(dead_code)]\npub fn a() {}\n")
        crate = lint_policy.scan(root, {"target", ".git"})
        if ("src/lib.rs", "dead_code") not in crate:
            print("lint-policy self-test: crate allow missed", file=sys.stderr)
            return 1
        write(
            root,
            "src/lib.rs",
            '// #[allow(dead_code)]\nconst TEXT: &str = "#[allow(clippy::unwrap_used)]";\n',
        )
        hidden = lint_policy.scan(root, {"target", ".git"})
        if hidden:
            print("lint-policy self-test: comment or literal flagged", file=sys.stderr)
            return 1
        rendered = lint_policy.render_baseline(one)
        if "too_many_lines = 1" not in rendered:
            print("lint-policy self-test: baseline render", file=sys.stderr)
            return 1
    print("lint-policy self-test ok")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
