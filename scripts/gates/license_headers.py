#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Check per-repo license files, metadata and SPDX headers on new source files.

Existing files are grandfathered by ``license-header-baseline.txt`` next to
this script; a new source file must carry
``SPDX-License-Identifier: MIT OR Apache-2.0``. The gate also verifies the
repository ships both license texts and declares the same SPDX expression in
its Rust, Python and JS package metadata.
"""

from __future__ import annotations

import json
import pathlib
import re
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]
SPDX = "SPDX-License-Identifier: MIT OR Apache-2.0"
EXPRESSION = "MIT OR Apache-2.0"
EXTS = (".rs", ".py", ".go", ".sh", ".js", ".mjs", ".cjs", ".ts", ".tsx")
BASELINE = pathlib.Path("scripts/gates/license-header-baseline.txt")
LICENSE_RE = re.compile(r'license\s*=\s*"MIT OR Apache-2\.0"')
JS_LICENSE_RE = re.compile(r'"license"\s*:\s*"MIT OR Apache-2\.0"')
CRATE_LICENSE_RE = re.compile(
    r'(license\.workspace\s*=\s*true|license\s*=\s*"MIT OR Apache-2\.0")'
)
GO_MOD_RE = re.compile(r"^\s*[A-Za-z0-9_.-]+\s+v[^\s]+")


def is_source(path: pathlib.Path) -> bool:
    """Return whether a tracked file is source code that needs a header."""
    if path.suffix in EXTS:
        return True
    if path.suffix:
        return False
    try:
        first = path.read_text(encoding="utf-8", errors="ignore").splitlines()[:1]
    except OSError:
        return False
    return bool(
        first
        and first[0].startswith("#!")
        and ("python" in first[0] or "sh" in first[0])
    )


def has_header(path: pathlib.Path) -> bool:
    """Return whether the first ten lines name the repository SPDX expression."""
    try:
        head = path.read_text(encoding="utf-8", errors="ignore").splitlines()[:10]
    except OSError:
        return False
    return any(SPDX in line for line in head)


def tracked(root: pathlib.Path) -> list[str]:
    """List tracked files, failing cannot-run when git refuses."""
    result = subprocess.run(
        ["git", "ls-files", "-z"], cwd=root, capture_output=True, check=False
    )
    if result.returncode != 0:
        raise SystemExit(2)
    return [p for p in result.stdout.decode().split("\0") if p]


def check_license_files(root: pathlib.Path) -> list[str]:
    """Verify both license texts exist."""
    return [
        f"missing {name}"
        for name in ("LICENSE-MIT", "LICENSE-APACHE")
        if not (root / name).is_file()
    ]


def check_metadata(root: pathlib.Path) -> list[str]:
    """Verify manifest license expressions."""
    problems: list[str] = []
    checks = [
        ("Cargo.toml", LICENSE_RE),
        ("pyproject.toml", LICENSE_RE),
        ("package.json", JS_LICENSE_RE),
    ]
    for rel, pattern in checks:
        manifest = root / rel
        if manifest.is_file() and not pattern.search(
            manifest.read_text(encoding="utf-8")
        ):
            problems.append(f"{rel} does not declare license {EXPRESSION}")
    return problems


def check_crates(root: pathlib.Path) -> list[str]:
    """Verify crate manifests carry the license and deny policy allows it."""
    problems: list[str] = []
    for manifest in sorted(root.glob("crates/*/Cargo.toml")):
        head = manifest.read_text(encoding="utf-8").split("[dependencies]")[0]
        if not CRATE_LICENSE_RE.search(head):
            problems.append(
                f"{manifest.relative_to(root)} does not declare the workspace license"
            )
    deny = root / "deny.toml"
    if deny.is_file():
        deny_text = deny.read_text(encoding="utf-8")
        if (
            "[licenses]" not in deny_text
            or "MIT" not in deny_text
            or "Apache-2.0" not in deny_text
        ):
            problems.append(
                "deny.toml missing the license allowlist for MIT/Apache-2.0"
            )
    return problems


def check_go_dependencies(root: pathlib.Path) -> list[str]:
    """Verify Go dependencies stay within the owner's own module namespace."""
    gomod = root / "go.mod"
    if not gomod.is_file():
        return []
    return [
        f"go.mod dependency needs a license review: {line.strip()}"
        for line in gomod.read_text(encoding="utf-8").splitlines()
        if GO_MOD_RE.match(line) and "github.com/Automata-Harness/" not in line
    ]


def check_headers(root: pathlib.Path) -> list[str]:
    """Verify new source files carry SPDX or are grandfathered."""
    baseline_file = root / BASELINE
    baseline = set()
    if baseline_file.is_file():
        baseline = {
            line.strip()
            for line in baseline_file.read_text(encoding="utf-8").splitlines()
            if line.strip() and not line.startswith("#")
        }
    problems: list[str] = []
    for rel in tracked(root):
        path = root / rel
        if not path.is_file() or not is_source(path):
            continue
        if rel not in baseline and not has_header(path):
            problems.append(
                f"source file lacks SPDX header and is not grandfathered: {rel}"
            )
    return problems


def check_dependency_metadata(root: pathlib.Path) -> list[str]:
    """Validate lockfile license metadata for tracked JS packages."""
    lock = root / "tests/web/package-lock.json"
    if not lock.is_file():
        return []
    data = json.loads(lock.read_text(encoding="utf-8"))
    allowed = {"MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC"}
    problems: list[str] = []
    for name, entry in data.get("packages", {}).items():
        if not name or entry.get("link"):
            continue
        license_name = entry.get("license")
        if license_name not in allowed:
            problems.append(
                f"{name}: unapproved or missing JS license {license_name!r}"
            )
    return problems


def check(root: pathlib.Path) -> list[str]:
    """Return all license violations for one repository checkout."""
    problems: list[str] = []
    problems.extend(check_license_files(root))
    problems.extend(check_metadata(root))
    problems.extend(check_crates(root))
    problems.extend(check_go_dependencies(root))
    problems.extend(check_dependency_metadata(root))
    problems.extend(check_headers(root))
    return problems


def self_test() -> int:
    """Exercise positive and negative fixtures in a temporary repository."""
    scratch = pathlib.Path("/tmp/opencode")  # noqa: S108 (approved scratch root)
    with tempfile.TemporaryDirectory(dir=scratch if scratch.is_dir() else None) as tmp:
        base = pathlib.Path(tmp)
        (base / "LICENSE-MIT").write_text("MIT\n", encoding="utf-8")
        (base / "LICENSE-APACHE").write_text("Apache\n", encoding="utf-8")
        (base / "Cargo.toml").write_text(
            '[workspace.package]\nlicense = "MIT OR Apache-2.0"\n', encoding="utf-8"
        )
        (base / "scripts/gates").mkdir(parents=True)
        (base / "scripts/gates/license-header-baseline.txt").write_text(
            "old.rs\n", encoding="utf-8"
        )
        (base / "old.rs").write_text("fn old() {}\n", encoding="utf-8")
        (base / "new.rs").write_text(
            "// SPDX-License-Identifier: MIT OR Apache-2.0\nfn new() {}\n",
            encoding="utf-8",
        )
        subprocess.run(["git", "init", "-q"], cwd=base, check=True)
        subprocess.run(["git", "add", "."], cwd=base, check=True)
        if check(base):
            print("license self-test: clean fixture refused", file=sys.stderr)
            return 1
        (base / "bad.rs").write_text("fn bad() {}\n", encoding="utf-8")
        subprocess.run(["git", "add", "bad.rs"], cwd=base, check=True)
        if not check(base):
            print("license self-test: unheaded new file accepted", file=sys.stderr)
            return 1
    print("license-header self-test ok")
    return 0


def main() -> int:
    """Run check or self-test."""
    if "--self-test" in sys.argv:
        return self_test()
    problems = check(ROOT)
    if problems:
        for problem in problems:
            print(f"license-header: {problem}", file=sys.stderr)
        return 1
    print("license-header: license files, metadata and new-file SPDX headers clean")
    return 0


if __name__ == "__main__":
    sys.exit(main())
