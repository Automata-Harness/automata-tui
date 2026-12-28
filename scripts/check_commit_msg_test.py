#!/usr/bin/env python3
"""Tests for the commit message checker.

A checker that refuses everything is as useless as one that accepts everything,
so both directions are tested: the messages this repository writes must pass,
and the messages the format forbids must fail with the right reason.

The other half is that the hook actually runs. A checker installed as a hook
that git never calls enforces nothing, which is how commits were created and
then refused by the gate. The test builds a scratch repository outside this
checkout, points its `core.hooksPath` at a directory another project owns, runs
`scripts/install-hooks.sh` there, and commits: `toolish: probe` must be
refused and an Angular type must succeed. A second test asserts that
`git rev-parse --git-path hooks` names a directory inside this repository.

Usage
    python3 scripts/check_commit_msg_test.py [-v]

Exit codes
    0  all tests pass
    1  a test failed
    2  the tests could not run
"""

from __future__ import annotations

import argparse
import contextlib
import errno
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Callable

HERE = Path(__file__).resolve().parent
CHECKER = HERE / "check-commit-msg"
INSTALL_HOOKS = HERE / "install-hooks.sh"
REPO_ROOT = HERE.parent

VERBOSE = False

ACCEPT: list[tuple[str, str]] = [
    ("feat(core): add ordered identifiers", "a plain feature subject"),
    ("fix(config): refuse an unknown key", "a plain fix subject"),
    ("test(coord): drive the board end to end", "a test subject"),
    (
        "feat(workspace): scaffold the crate census and the offline gate",
        "a subject at 60 characters",
    ),
    (
        "feat(coord): add a read-only wave report and json status",
        "hyphenated scope words",
    ),
    (
        (
            "feat(workspace): scaffold the census\n\n"
            "The crates are generated, not hand-written, so an item edits its own\n"
            "crate and two items can run in parallel.\n"
        ),
        "a subject and a wrapped body",
    ),
    (
        "revert: undo the census rewrite\n",
        "a type with no scope",
    ),
    (
        (
            "docs(adr): record the four item states\n\n"
            "# This comment is git template noise and is ignored.\n"
        ),
        "comment lines are stripped",
    ),
    (
        (
            "chore: tighten the gate\n\n"
            "Body line.\n"
            "# ------------------------ >8 ------------------------\n"
            "Everything after the scissors is ignored, including this very long line "
            "which would otherwise be over the limit.\n"
        ),
        "the scissors line ends the message",
    ),
    (
        "perf(index): cut the walk in half\n\nxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\n",
        "a body line of exactly 80 characters",
    ),
    ("style(core): normalise the padding", "the style type"),
    ("build(deps): pin the workspace resolver", "the build type"),
    ("ci(gate): run the offline gate", "the ci type"),
    ("refactor(coord): split the wave report", "the refactor type"),
]

REFUSE: list[tuple[str, str, str]] = [
    ("Feat(core): add identifiers", "capitalised type", "is not one of"),
    ("feat(core): add identifiers.", "trailing period", "ends with a period"),
    ("feat(core): Added identifiers", "not imperative", "not imperative"),
    ("feat(core): fixes the bug", "not imperative", "not imperative"),
    ("feature(core): add identifiers", "unknown type", "is not one of"),
    ("feat(Core): add identifiers", "bad scope", "not lowercase"),
    ("feat(core) add identifiers", "no separator", "is not `type(scope)"),
    ("feat(core): ", "empty description", "description is empty"),
    (
        (
            "feat(core): a subject that is far too long to be accepted by the checker "
            "because it runs past the limit"
        ),
        "over the limit",
        "over 72",
    ),
    (
        (
            "feat(core): add identifiers\n\nA body line that is far too long to be "
            "accepted because it goes past the seventy-two character limit."
        ),
        "body over the limit",
        "over 80",
    ),
    (
        "feat(core): add identifiers\nbody without a blank line",
        "no blank line",
        "separated from the subject by a blank line",
    ),
    ("", "empty message", "cannot run"),
    ("   \n\n", "blank message", "cannot run"),
    ("cleanup: remove the stale fixture", "a foreign type: cleanup", "is not one of"),
    ("wip: probe", "a foreign type: wip", "is not one of"),
    ("merge: land the branch", "a foreign type: merge", "is not one of"),
    ("upgrade: bump the toolchain", "a foreign type: upgrade", "is not one of"),
    ("ui(tui): widen the feed", "a foreign type: ui", "is not one of"),
    ("toolish: probe", "a type no list names", "is not one of"),
]


GRANDFATHERED = REPO_ROOT / "scripts" / "commit-format-grandfathered.txt"


def load_grandfathered() -> dict[str, str]:
    """Read the exception list: `<sha> <reason>`, one per line, `#` comments.

    An exception is a commit whose message cannot be fixed because this
    repository forbids rewriting history. Listing it by sha with a reason is the
    honest alternative to either weakening the rule or pretending the commit is
    not there.
    """
    if not GRANDFATHERED.exists():
        return {}
    entries: dict[str, str] = {}
    for raw in GRANDFATHERED.read_text(encoding="utf-8").splitlines():
        entry = raw.strip()
        if not entry or entry.startswith("#"):
            continue
        sha, _, reason = entry.partition(" ")
        entries[sha.strip()] = reason.strip() or "(no reason recorded)"
    return entries


def run_checker(message: str, *extra: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(CHECKER), "--stdin", *extra],
        input=message,
        capture_output=True,
        text=True,
        check=False,
    )


def scratch_root() -> Path:
    """Build fixtures outside this checkout.

    `AUTOMATA_TEST_TMPDIR` is the root `automata_testkit` uses; without it, the fixed
    `/tmp/opencode` root, never the process temporary directory, which honours
    `TMPDIR`. A fixture inside the checkout would itself be in a git repository,
    and this test builds repositories of its own: the parent's `.git` must not
    answer for them.
    """
    base = Path(os.environ.get("AUTOMATA_TEST_TMPDIR") or "/tmp/opencode")
    root = base / "automata-commit-msg-test"
    root.mkdir(parents=True, exist_ok=True)
    return root


def scratch_environment() -> dict[str, str]:
    """Return the environment a scratch repository is built and committed in.

    `GIT_CEILING_DIRECTORIES` stops discovery at the fixture root. The empty
    global configuration keeps the operator's `core.hooksPath` out of the
    fixture: the foreign path is set here on purpose, so the test proves the
    install script reclaims it rather than inheriting one that happens to work.
    """
    root = scratch_root()
    empty = root / "gitconfig-empty"
    empty.touch(exist_ok=True)
    environment = dict(os.environ)
    environment["GIT_CEILING_DIRECTORIES"] = str(root)
    environment["GIT_CONFIG_NOSYSTEM"] = "1"
    environment["GIT_CONFIG_GLOBAL"] = str(empty)
    return environment


def run_git(
    root: Path, *arguments: str, env: dict[str, str] | None = None
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", *arguments],
        cwd=root,
        capture_output=True,
        text=True,
        check=False,
        env=env,
    )


def init_scratch_repository(root: Path, environment: dict[str, str]) -> list[str]:
    """Initialise a scratch repository with its identity and the git switch.

    `git commit` and `git merge` start `git maintenance run --auto --detach`,
    and that child outlives the command: it takes
    `.git/objects/maintenance.lock` while it runs, so a fixture removed in that
    window fails with ENOTEMPTY. A scratch repository is not a repository
    anyone maintains: switch the spawn off. H8.85 fixed the board fixture the
    same way, and `check_fixture_removal` asserts the switch, so deleting it
    reds a case instead of leaving a once-in-a-run flake.
    """
    init = run_git(root, "init", "-q", "-b", "main", env=environment)
    if init.returncode != 0:
        return [f"git init failed: {init.stderr.strip()}"]
    for key, value in (
        ("user.email", "test@example.invalid"),
        ("user.name", "test"),
        ("maintenance.auto", "false"),
    ):
        configured = run_git(root, "config", key, value, env=environment)
        if configured.returncode != 0:
            return [f"git config {key} failed: {configured.stderr.strip()}"]
    return []


# How many times a fixture removal is walked before the tree is called a leak.
# A git child that outlives its command can add an entry to `.git/objects`
# between the walk's scandir and its rmdir; the child is short-lived, and a
# retry is a re-walk, never a sleep, because the fixture does not own the child
# and waiting on it is exactly the synchronisation AGENTS.md forbids. The
# board's fixture carries the same bound for the same race (H8.85).
REMOVAL_ATTEMPTS = 5


def remove_fixture(
    root: Path,
    name: str,
    *,
    rmtree: Callable[..., None] = shutil.rmtree,
    attempts: int = REMOVAL_ATTEMPTS,
) -> None:
    """Remove a fixture, and say so if it cannot.

    A cleanup that fails silently is a cleanup nobody hears about; the harness
    leaked 2.4 GiB that way. This raises instead.

    `git commit` starts `git maintenance run --auto --detach`, and that child
    outlives the command: it takes `.git/objects/maintenance.lock` while it
    runs, so a removal that walks `.git/objects` in that window lists the
    directory and then finds the lock at rmdir. ENOTEMPTY there is a child, not
    a leak. The walk is retried a bounded number of times, and a tree that
    survives every attempt is raised with its path - the fixture cannot be
    silently left behind. `rmtree` is a keyword so a case can inject the race;
    the default is the real one.
    """

    def repair(
        function: Callable[[str], object], path: str, error: BaseException
    ) -> None:
        # A read-only directory inside the fixture (git makes some) blocks the
        # unlink of its children. Make it writable and retry in place where the
        # callable takes a path alone; for the rest, re-raise so the whole walk
        # is retried with the permission now repaired.
        with contextlib.suppress(OSError):
            Path(path).chmod(0o700)
        if function in (os.unlink, os.rmdir):
            try:
                function(path)
            except OSError:
                pass
            else:
                return
        raise error

    if not root.exists():
        return
    last: OSError | None = None
    for _ in range(attempts):
        try:
            rmtree(root, onexc=repair)
        except OSError as error:
            last = error
            if not root.exists():
                return
            continue
        return
    raise AssertionError(
        f"{name}: the fixture at {root} survived {attempts} removal attempts; "
        f"the last error was {last}"
    )


def check_scratch_hook() -> list[str]:
    """Install the hook into a scratch repository and make it decide a commit.

    The repository starts with `core.hooksPath` naming a directory outside it
    whose `commit-msg` accepts everything. That is H8.22's defect in miniature:
    another project's hook decides this repository's commits. The install script
    must reclaim the path, and the installed hook must then refuse
    `toolish: probe` and accept an Angular type. A test that only compared two
    lists would pass while the hook stayed dead.
    """
    problems: list[str] = []
    root = Path(tempfile.mkdtemp(prefix="repo-", dir=scratch_root()))
    foreign = Path(tempfile.mkdtemp(prefix="foreign-hooks-", dir=scratch_root()))
    environment = scratch_environment()

    if root.resolve().is_relative_to(REPO_ROOT.resolve()):
        remove_fixture(root, "the scratch repository")
        remove_fixture(foreign, "the foreign hook directory")
        return [f"the scratch repository {root} is inside the checkout"]

    try:
        failed = init_scratch_repository(root, environment)
        if failed:
            return failed

        scripts = root / "scripts"
        scripts.mkdir()
        for source in (INSTALL_HOOKS, CHECKER):
            shutil.copy2(source, scripts / source.name)

        foreign_hook = foreign / "commit-msg"
        foreign_hook.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
        foreign_hook.chmod(0o755)
        configured = run_git(
            root, "config", "core.hooksPath", str(foreign), env=environment
        )
        if configured.returncode != 0:
            return [f"git config core.hooksPath failed: {configured.stderr.strip()}"]

        installed = subprocess.run(
            ["sh", str(scripts / "install-hooks.sh")],
            cwd=root,
            capture_output=True,
            text=True,
            check=False,
            env=environment,
        )
        if installed.returncode != 0:
            return [
                (
                    "install-hooks.sh failed in the scratch repository: "
                    f"{installed.stderr.strip()}"
                )
            ]
        if "reclaimed core.hooksPath" not in installed.stdout:
            problems.append(
                "install-hooks.sh did not reclaim a core.hooksPath outside the "
                f"checkout; it said: {installed.stdout.strip()}"
            )

        unset = run_git(root, "config", "--get", "core.hooksPath", env=environment)
        if unset.returncode == 0:
            problems.append(f"core.hooksPath is still set to {unset.stdout.strip()!r}")

        hooks = run_git(root, "rev-parse", "--git-path", "hooks", env=environment)
        if hooks.returncode != 0:
            problems.append(f"cannot resolve the scratch hooks path: {hooks.stderr}")
        else:
            hooks_path = Path(hooks.stdout.strip())
            if not hooks_path.is_absolute():
                hooks_path = root / hooks_path
            if not hooks_path.resolve().is_relative_to(root.resolve()):
                problems.append(
                    "the hook was installed outside the scratch repository: "
                    f"{hooks_path}"
                )

        (root / "probe.txt").write_text("probe\n", encoding="utf-8")
        added = run_git(root, "add", "probe.txt", env=environment)
        if added.returncode != 0:
            return [*problems, f"git add failed: {added.stderr.strip()}"]

        refused = run_git(root, "commit", "-m", "toolish: probe", env=environment)
        if refused.returncode == 0:
            problems.append("the scratch hook accepted 'toolish: probe'")
        elif "commit message refused" not in refused.stderr:
            problems.append(
                "the commit failed without the checker's refusal: "
                f"{refused.stderr.strip()}"
            )
        else:
            reason = next(
                (
                    line.strip()
                    for line in refused.stderr.splitlines()
                    if "is not one of" in line
                ),
                "",
            )
            print(
                f"ok    hook: a scratch repository refused 'toolish: probe' ({reason})"
            )

        created = run_git(root, "rev-parse", "--verify", "HEAD", env=environment)
        if created.returncode == 0:
            problems.append("'toolish: probe' left a commit behind")

        accepted = run_git(root, "commit", "-m", "feat: probe", env=environment)
        if accepted.returncode != 0:
            problems.append(
                "the scratch hook refused 'feat: probe': " + accepted.stderr.strip()
            )
        else:
            subject = run_git(root, "log", "-1", "--format=%s", env=environment)
            if subject.stdout.strip() != "feat: probe":
                problems.append(
                    f"the scratch commit subject is {subject.stdout.strip()!r}"
                )
            else:
                print("ok    hook: a scratch repository accepted 'feat: probe'")
    finally:
        remove_fixture(root, "the scratch hook repository")
        remove_fixture(foreign, "the foreign hook directory")
    return problems


def check_fixture_removal() -> list[str]:
    """Prove a scratch repository's removal survives a git child's lock.

    `git commit` starts `git maintenance run --auto --detach`; the child takes
    `.git/objects/maintenance.lock` after the command returns, so a removal
    that walks `.git/objects` in that window lists the directory and then finds
    the lock at rmdir. The real window is milliseconds and cannot be timed from
    a test, so the shape is injected: the first walk plants the lock and raises
    the ENOTEMPTY the real walk would raise, and the bounded retry removes the
    tree. The config assertion is the half a mutation can see: without the
    switch git spawns the child, and the suite is one race from a red run that
    looks like nothing the case did.
    """
    problems: list[str] = []
    root = Path(tempfile.mkdtemp(prefix="repo-", dir=scratch_root()))
    environment = scratch_environment()
    try:
        failed = init_scratch_repository(root, environment)
        if failed:
            return failed

        configured = run_git(
            root, "config", "--get", "maintenance.auto", env=environment
        )
        if configured.stdout.strip() != "false":
            problems.append(
                "the scratch repository would start `git maintenance run "
                "--auto --detach`, the child that races `.git/objects`: "
                f"{configured.stderr.strip() or 'maintenance.auto is not set'}"
            )

        (root / "probe.txt").write_text("probe\n", encoding="utf-8")
        added = run_git(root, "add", "probe.txt", env=environment)
        if added.returncode != 0:
            return [*problems, f"git add failed: {added.stderr.strip()}"]
        committed = run_git(root, "commit", "-qm", "chore: probe", env=environment)
        if committed.returncode != 0:
            return [*problems, f"git commit failed: {committed.stderr.strip()}"]

        objects = root / ".git" / "objects"
        lock = objects / "maintenance.lock"
        real = shutil.rmtree
        calls: list[Path] = []

        def racing_rmtree(path: str, *, onexc: Callable[..., object]) -> None:
            calls.append(Path(path))
            if len(calls) == 1:
                # The child's lock appears after the walk has listed objects.
                lock.write_text("", encoding="utf-8")
                raise OSError(errno.ENOTEMPTY, "Directory not empty", str(objects))
            return real(path, onexc=onexc)

        remove_fixture(root, "the scratch removal repository", rmtree=racing_rmtree)
        if len(calls) != 2:
            problems.append(f"the removal was walked {len(calls)} times, not retried")
        if root.exists():
            problems.append(f"the fixture at {root} survived the retry")
    finally:
        remove_fixture(root, "the scratch removal repository")
    if not problems:
        print("ok    hook: a scratch repository survived a racing removal lock")
    return problems


def check_hook_ownership() -> list[str]:
    """Require the effective hooks directory to be one this repository owns.

    `git rev-parse --git-path hooks` answers the path git will actually use: it
    applies `core.hooksPath` when set and the shared hooks directory otherwise.
    A path outside the checkout is another project's rules, which is the defect
    H8.22 records; it is refused here rather than noticed in a commit.
    """
    resolved = run_git(REPO_ROOT, "rev-parse", "--git-path", "hooks")
    if resolved.returncode != 0:
        return [f"cannot resolve the hooks directory: {resolved.stderr.strip()}"]
    hooks = Path(resolved.stdout.strip())
    if not hooks.is_absolute():
        hooks = REPO_ROOT / hooks
    hooks = hooks.resolve()

    roots: list[Path] = []
    for argument in ("--git-common-dir", "--show-toplevel"):
        answer = run_git(REPO_ROOT, "rev-parse", argument)
        if answer.returncode != 0:
            return [f"cannot resolve {argument}: {answer.stderr.strip()}"]
        candidate = Path(answer.stdout.strip())
        if not candidate.is_absolute():
            candidate = REPO_ROOT / candidate
        roots.append(candidate.resolve())

    if not any(hooks.is_relative_to(root) for root in roots):
        named = ", ".join(str(root) for root in roots)
        return [
            (
                f"git uses the hooks directory {hooks}, outside this checkout "
                f"({named}); core.hooksPath belongs to another project"
            )
        ]
    if not hooks.is_dir():
        return [f"the hooks directory {hooks} is not a directory"]
    print(f"ok    hook: git uses {hooks}, inside this repository")
    return []


def main(argv: list[str]) -> int:
    global VERBOSE
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("-v", "--verbose", action="store_true")
    args = parser.parse_args(argv)
    VERBOSE = args.verbose

    if not CHECKER.exists():
        print(f"cannot run: {CHECKER} does not exist", file=sys.stderr)
        return 2
    if not INSTALL_HOOKS.exists():
        print(f"cannot run: {INSTALL_HOOKS} does not exist", file=sys.stderr)
        return 2
    if shutil.which("git") is None:
        print("cannot run: git is not installed", file=sys.stderr)
        return 2

    failures = 0

    for message, label in ACCEPT:
        proc = run_checker(message)
        if proc.returncode == 0:
            if VERBOSE:
                print(f"ok    accept: {label}")
        else:
            failures += 1
            print(f"FAIL  accept: {label}")
            print(f"      refused with: {proc.stderr.strip()}")

    for message, label, expected in REFUSE:
        proc = run_checker(message)
        if proc.returncode == 0:
            failures += 1
            print(f"FAIL  refuse: {label}")
            print("      was accepted")
            continue
        if expected not in proc.stderr:
            failures += 1
            print(f"FAIL  refuse: {label}")
            print(
                f"      expected {expected!r} in the refusal, got: {proc.stderr.strip()}"
            )
            continue
        if VERBOSE:
            print(f"ok    refuse: {label}")

    # Mode-specific checks: PR title mode ignores the body; DCO requires a
    # well-formed Signed-off-by trailer; Angular uses the BREAKING CHANGE
    # footer rather than type!:.
    flag_cases: list[tuple[str, tuple[str, ...], int, str]] = [
        (
            "feat(core): add identifiers\nbody without blank line and " + "x" * 100,
            ("--subject-only",),
            0,
            "",
        ),
        (
            "feat(core): add identifiers\n\nSigned-off-by: A <a@example.test>",
            ("--require-signoff",),
            0,
            "",
        ),
        (
            "feat(core): add identifiers\n\nSigned-off-by: nobody",
            ("--require-signoff",),
            1,
            "not a valid Signed-off-by",
        ),
        (
            "feat(core): add identifiers",
            ("--require-signoff",),
            1,
            "Signed-off-by trailer is required",
        ),
        (
            "feat(core): add identifiers\n\nBREAKING CHANGE: drop the old API",
            (),
            0,
            "",
        ),
        (
            "feat(core): add identifiers\n\nBREAKING CHANGE:",
            (),
            1,
            "empty BREAKING CHANGE footer",
        ),
        (
            "feat(core)!: add identifiers",
            (),
            1,
            "is not closed with",
        ),
    ]
    for message, flags, wanted, expected in flag_cases:
        proc = run_checker(message, *flags)
        if proc.returncode != wanted:
            failures += 1
            print(f"FAIL  flags: {flags!r} returned {proc.returncode}, wanted {wanted}")
            print(f"      {proc.stderr.strip()}")
        elif expected and expected not in proc.stderr:
            failures += 1
            print(f"FAIL  flags: {flags!r} refused without {expected!r}")
            print(f"      {proc.stderr.strip()}")
        elif VERBOSE:
            print(f"ok    flags: {flags!r} -> {wanted}")

    # The hook is the other half of the rule, and it is tested by doing rather
    # than by reading a second type list. The install script must reclaim a
    # `core.hooksPath` another project owns in a scratch repository, and the
    # hook it installs must decide an actual commit; the live checkout's
    # effective hooks directory must be one this repository owns.
    hook_checks = (check_scratch_hook, check_fixture_removal, check_hook_ownership)
    for check in hook_checks:
        try:
            problems = check()
        except AssertionError as error:
            problems = [str(error)]
        for problem in problems:
            failures += 1
            print(f"FAIL  hook: {problem}")

    # The messages actually in this repository's history must pass, or the
    # checker and the practice have diverged. Two documented exceptions exist
    # and neither is silent: a grandfathered commit is listed by sha with a
    # reason, and a merge commit is checked by the same rule as any other,
    # because the coordinator writes its landing message by hand.
    grandfather = load_grandfathered()

    log = subprocess.run(
        ["git", "log", "--format=%H%x00%B%x00", "-n", "80"],
        cwd=REPO_ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    checked = 0
    skipped = 0
    if log.returncode == 0:
        fields = log.stdout.split("\x00")
        for index in range(0, len(fields) - 1, 2):
            sha = fields[index].strip()
            body = fields[index + 1]
            if not sha:
                continue
            if sha in grandfather:
                skipped += 1
                if VERBOSE:
                    print(f"skip  {sha[:8]} grandfathered: {grandfather[sha]}")
                continue
            checked += 1
            proc = run_checker(body)
            if proc.returncode != 0:
                failures += 1
                print(f"FAIL  history: {sha[:8]} does not satisfy the checker")
                print(f"      {proc.stderr.strip()}")

    # A grandfather entry that names a commit which is no longer in the history
    # is dead weight, and a list that never shrinks stops being a record of an
    # exception and becomes a permanent exemption.
    known = set(
        subprocess.run(
            ["git", "rev-list", "--all"],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            check=False,
        ).stdout.split()
    )
    for sha in grandfather:
        if sha not in known:
            failures += 1
            print(f"FAIL  grandfather: {sha[:8]} is not a commit in this repository")
    if VERBOSE or skipped:
        print(f"      {checked} commits checked, {skipped} grandfathered")

    total = len(ACCEPT) + len(REFUSE) + len(hook_checks)
    if failures:
        print(f"\n{failures} failure(s) across {total} cases, history and hook")
        return 1
    print(f"\n{total} cases pass, and {checked} commits of history satisfy the checker")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
