#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Enforce the zero-lint-suppression policy with a per-file ratchet.

The policy allows a reviewed baseline of existing suppressions and fails when a
file gains one. A removed suppression is not a failure: the ratchet only moves
down. The baseline is deliberately per file and per lint, so a new suppression
cannot hide behind an old one in the same file.
"""

from __future__ import annotations

import argparse
import collections
import pathlib
import re
import sys
import tomllib

ATTRIBUTE = re.compile(r"#!?\[(allow|expect)\((?P<lints>[^]]*)\)\]", re.DOTALL)
DEFAULT_SKIP = {"target", ".git"}
NL = chr(10)
BACKSLASH = chr(92)
QUOTE = chr(34)


def lint_names(lints: str) -> list[str]:
    """Return the bare lint names in one attribute list."""
    names: list[str] = []
    for part in lints.split(","):
        name = part.strip()
        if not name:
            continue
        names.append(name.split("::")[-1])
    return names


def in_comment_or_literal(text: str, offset: int) -> bool:
    """Return whether an offset sits in a line comment or quoted literal."""
    line_start = text.rfind(NL, 0, offset) + 1
    prefix = text[line_start:offset]
    if prefix.lstrip().startswith(("//", "/*", "*")):
        return True
    quotes = 0
    escaped = False
    for char in prefix:
        if escaped:
            escaped = False
        elif char == BACKSLASH:
            escaped = True
        elif char == QUOTE:
            quotes += 1
    return quotes % 2 == 1


def scan(root: pathlib.Path, skip: set[str]) -> collections.Counter[tuple[str, str]]:
    """Count allow/expect attributes per relative file and lint."""
    counts: collections.Counter[tuple[str, str]] = collections.Counter()
    for path in sorted(root.rglob("*.rs")):
        if any(part in skip for part in path.relative_to(root).parts):
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except OSError:
            continue
        for match in ATTRIBUTE.finditer(text):
            if in_comment_or_literal(text, match.start()):
                continue
            for name in lint_names(match.group("lints")):
                counts[(path.relative_to(root).as_posix(), name)] += 1
    return counts


def load_baseline(path: pathlib.Path) -> dict[str, dict[str, int]]:
    """Load the files table from a baseline TOML, or an empty baseline."""
    if not path.exists():
        return {}
    data = tomllib.loads(path.read_text(encoding="utf-8"))
    files = data.get("files", {})
    if not isinstance(files, dict):
        message = f"{path}: [files] must be a table"
        raise TypeError(message)
    baseline: dict[str, dict[str, int]] = {}
    for file_name, lints in files.items():
        if not isinstance(file_name, str) or not isinstance(lints, dict):
            message = f"{path}: malformed baseline entry"
            raise TypeError(message)
        baseline[file_name] = {
            str(name): int(count)
            for name, count in lints.items()
            if isinstance(name, str) and isinstance(count, int)
        }
    return dict(baseline)


def problems(
    counts: collections.Counter[tuple[str, str]],
    baseline: dict[str, dict[str, int]],
) -> list[str]:
    """Return every file/lint whose suppression count exceeds the baseline."""
    found: list[str] = []
    for (file_name, lint), count in sorted(counts.items()):
        allowed = baseline.get(file_name, {}).get(lint, 0)
        if count > allowed:
            found.append(f"{file_name}: {lint} {count} > {allowed}")
    return found


def render_baseline(counts: collections.Counter[tuple[str, str]]) -> str:
    """Render the current counts as a baseline TOML."""
    grouped: dict[str, dict[str, int]] = {}
    for (file_name, lint), count in counts.items():
        grouped.setdefault(file_name, {})[lint] = count
    lines = ["[files]"]
    for file_name in sorted(grouped):
        lines.append(f'[files."{file_name}"]')
        lines.extend(
            f"{lint} = {grouped[file_name][lint]}"
            for lint in sorted(grouped[file_name])
        )
        lines.append("")
    return NL.join(lines).rstrip() + NL


def main() -> int:
    """Run the scan, write a baseline, or compare against one."""
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=pathlib.Path, default=pathlib.Path())
    parser.add_argument("--baseline", type=pathlib.Path)
    parser.add_argument("--write-baseline", action="store_true")
    parser.add_argument("--skip", action="append", default=[])
    args = parser.parse_args()
    root = args.root.resolve()
    if not root.is_dir():
        print(f"lint-policy: {root} is not a directory", file=sys.stderr)
        return 2
    skip = set(DEFAULT_SKIP) | set(args.skip)
    try:
        counts = scan(root, skip)
        if args.write_baseline:
            destination = args.baseline or root / "ops" / "lint-baseline.toml"
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_text(render_baseline(counts), encoding="utf-8")
            print(
                f"lint-policy: wrote {destination} ({sum(counts.values())} suppressions)"
            )
            return 0
        baseline = load_baseline(args.baseline) if args.baseline else {}
        found = problems(counts, baseline)
    except (OSError, ValueError, TypeError, tomllib.TOMLDecodeError) as error:
        print(f"lint-policy: {error}", file=sys.stderr)
        return 2
    if found:
        for problem in found:
            print(f"lint-policy: {problem}", file=sys.stderr)
        return 1
    print(f"lint-policy: {sum(counts.values())} suppressions within the baseline")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
