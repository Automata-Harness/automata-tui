#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Live-model plan scenario, opt-in with AUTOMATA_LIVE_PLAN=1.

The script drives a real TUI/daemon with the configured provider, asks the
plan agent to plan a small fixture, and records the plan-tool calls, the plan
file and the Todolist tab at each step. It is deliberately outside the gate:
the model is the only non-deterministic component, and a before/after pair is
the evidence for the prompt and tab fixes.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import sys
import tomllib
import traceback
from pathlib import Path
from typing import Any

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))

from agents_e2e import (  # noqa: E402
    ARTIFACTS,
    CannotRun,
    RealDaemon,
    cell_blocks,
    screenshot,
    tab_position,
)

LIVE_PROMPT = (
    "Plan the calc.py fix. Set the plan goal and success criteria, one ADR "
    "with two options, and one S implementation task with the exact unittest "
    "command. Git: main, per-task, rebase, angular, no push. Do not implement, "
    "do not write source, do not accept the plan, and do not ask questions. "
    "End your reply with a line containing only STOP; do not call "
    "ai.operator.stop."
)

CALC_FILES = {
    "README.md": (
        "# Live plan fixture\n\n"
        "The fixture exposes a bug: calc.add(2, 3) must return 5.\n"
        "Plan the fix, then build it and run the unittest.\n"
    ),
    "calc.py": (
        "# SPDX-License-Identifier: MIT OR Apache-2.0\n"
        "def add(left: int, right: int) -> int:\n"
        "    return left - right\n"
    ),
    "test_calc.py": (
        "# SPDX-License-Identifier: MIT OR Apache-2.0\n"
        "import unittest\n\n"
        "import calc\n\n\n"
        "class CalcTest(unittest.TestCase):\n"
        "    def test_add(self) -> None:\n"
        "        self.assertEqual(calc.add(2, 3), 5)\n\n\n"
        'if __name__ == "__main__":\n'
        "    unittest.main()\n"
    ),
}


class LiveModel:
    """The RealDaemon asks for a base URL only when no config is supplied."""

    base_url = ""


def live_config() -> tuple[str, Path | None]:
    home = Path.home()
    config = home / ".automata" / "config.toml"
    if not config.is_file():
        raise CannotRun(f"{config} is missing")
    text = config.read_text(encoding="utf-8")
    data = tomllib.loads(text)
    models = data.get("routing", {}).get("models", {})
    if not isinstance(models, dict) or not models:
        raise CannotRun("the user config has no routing.models entry")
    model = next(iter(models))
    if "[routing.roles]" not in text:
        text += f'\n[routing.roles]\nplan = ["{model}"]\nimplementation = ["{model}"]\n'
    credentials = home / ".automata" / "credentials.toml"
    return text, credentials if credentials.is_file() else None


def session_plan_path(daemon: RealDaemon) -> tuple[Path | None, str]:
    """Return the plan the session pointer names, or (None, '')."""
    sessions = daemon.workspace / ".automata" / "sessions"
    for pointer in sorted(sessions.glob("*/plan.json")):
        try:
            data = json.loads(pointer.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        name = data.get("plan")
        if not isinstance(name, str) or not name:
            continue
        path = daemon.workspace / ".automata" / "plans" / f"{name}.json"
        if path.is_file():
            return path, name
    return None, ""


def restart_with_pointer(daemon: RealDaemon) -> None:
    """Restart after an ai.operator.stop and keep the session plan link.

    The real model often ends its plan turn with ai.operator.stop, which sets
    the session's stop control. The host's policy actions then need a fresh
    session; the plan file is workspace-scoped and the pointer is copied to the
    new session so the Todolist projection follows it.
    """
    old_pointer = (
        daemon.workspace / ".automata" / "sessions" / daemon.session / "plan.json"
    )
    daemon.restart()
    if old_pointer.is_file():
        target = (
            daemon.workspace / ".automata" / "sessions" / daemon.session / "plan.json"
        )
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(old_pointer, target)
    daemon.client.wait(daemon.session, text="automata /", timeout_ms=15000)


def transcript(state: dict[str, Any]) -> list[dict[str, Any]]:
    out: list[dict[str, Any]] = []
    for block in state.get("transcript", []):
        if not isinstance(block, dict):
            continue
        kind = block.get("type")
        entry: dict[str, Any] = {"type": kind}
        if kind == "say":
            entry["text"] = str(block.get("text", ""))[:2000]
        elif kind == "cell":
            entry["code"] = str(block.get("code", ""))[:3000]
            entry["state"] = block.get("state")
            entry["result"] = str(block.get("result", ""))[:3000]
        else:
            entry["text"] = str(block.get("text", ""))[:500]
        out.append(entry)
    return out


def run(label: str, expect: str) -> dict[str, Any]:
    config, credentials = live_config()
    bundle = Path(
        os.environ.get("AUTOMATA_LIVE_BUNDLE", "/tmp/opencode/automata-plan-bundle")
    )
    if not bundle.is_dir():
        raise CannotRun(f"the plugin bundle {bundle} is missing")
    extra_env = {"AUTOMATA_BUNDLED_PLUGINS": str(bundle)}
    daemon_path = os.environ.get("AUTOMATA_LIVE_DAEMON")
    if daemon_path:
        extra_env["AUTOMATA_DAEMON"] = daemon_path
    report: dict[str, Any] = {
        "label": label,
        "expected": expect,
        "passed": False,
        "verdict": "fail",
        "checks": [],
        "screenshots": [],
        "plan": None,
        "transcript": [],
        "plan_file_exists": False,
        "plan_name": "",
        "plan_tools_called": False,
    }

    def check(name: str, ok: bool, actual: Any) -> bool:
        report["checks"].append({"name": name, "ok": bool(ok), "actual": actual})
        return bool(ok)

    try:
        with RealDaemon(
            f"live-{label}",
            LiveModel(),  # type: ignore[arg-type]
            CALC_FILES,
            [],
            provider_toml=config,
            credentials=credentials,
            extra_env=extra_env,
        ) as daemon:
            initial = daemon.client.screen(daemon.session)
            tab_line = next(
                (
                    line
                    for line in initial["text"].splitlines()
                    if "Conversation" in line
                ),
                "",
            )
            check("empty_tab_hidden", "Todolist" not in tab_line, tab_line)
            daemon.switch_agent("plan")
            try:
                daemon.client.keys(daemon.session, text=LIVE_PROMPT)
                marker = LIVE_PROMPT[:48]
                daemon.client.wait(daemon.session, text=marker, timeout_ms=5000)
                daemon.client.keys(daemon.session, keys=["enter"])

                def ready(state: dict[str, Any]) -> dict[str, Any] | None:
                    plan_path, _ = session_plan_path(daemon)
                    if plan_path is not None and state.get("status") in (
                        "complete",
                        "stopped",
                        "idle",
                        "failed",
                        "error",
                    ):
                        return state
                    return None

                state = daemon.wait(ready, "live plan", 420)
            except Exception as error:  # noqa: BLE001
                screen = daemon.client.screen(daemon.session)
                report["transcript"] = transcript(daemon.snapshot())
                plan_path, plan_name = session_plan_path(daemon)
                report["plan_file_exists"] = plan_path is not None
                report["plan_name"] = plan_name
                check("plan_ready", False, screen["text"][:4000])
                raise error
            report["transcript"] = transcript(state)
            cells = cell_blocks(state)
            code = "\n".join(str(cell.get("code", "")) for cell in cells)
            tools = ("plan_set_meta", "adr_add", "add_task", "validate_plan")
            report["plan_tools_called"] = all(name in code for name in tools)
            check(
                "plan_tools_called",
                report["plan_tools_called"],
                {name: name in code for name in tools},
            )
            if expect == "after":
                restart_with_pointer(daemon)
            plan_path, plan_name = session_plan_path(daemon)
            report["plan_file_exists"] = plan_path is not None
            report["plan_name"] = plan_name
            check("plan_file", report["plan_file_exists"], str(plan_path))
            if plan_path is not None:
                plan = json.loads(plan_path.read_text(encoding="utf-8"))
                report["plan"] = plan
                meta = plan.get("meta", {})
                goal = str(meta.get("goal", "")).strip()
                criteria = meta.get("success_criteria", [])
                git = meta.get("git", {})
                check("meta_goal", bool(goal), goal)
                check(
                    "success_criteria",
                    isinstance(criteria, list) and len(criteria) >= 1,
                    criteria,
                )
                check(
                    "git_policy",
                    git.get("integration") == "rebase"
                    and git.get("worktree_mode") == "per-task"
                    and git.get("commit_format") == "angular",
                    git,
                )
                adrs = plan.get("adrs", {})
                check(
                    "adr_present", isinstance(adrs, dict) and len(adrs) >= 1, list(adrs)
                )
                adr_id = ""
                if isinstance(adrs, dict) and adrs:
                    adr_id = next(iter(adrs))
                    adr = adrs[adr_id]
                    check(
                        "adr_options",
                        len(adr.get("options", [])) >= 2,
                        [option.get("name") for option in adr.get("options", [])],
                    )
                    check(
                        "adr_unattested",
                        not adr.get("attestation"),
                        adr.get("attestation"),
                    )
                    check(
                        "adr_has_sources",
                        bool(adr.get("sources")),
                        adr.get("sources"),
                    )
                items = plan.get("items", {})
                check(
                    "task_present",
                    isinstance(items, dict) and len(items) >= 1,
                    list(items) if isinstance(items, dict) else items,
                )
                if isinstance(items, dict) and items:
                    task = items[next(iter(items))]
                    check("task_size", task.get("size") == "S", task.get("size"))
                    check(
                        "task_kind",
                        task.get("kind") == "implementation",
                        task.get("kind"),
                    )
                    check(
                        "task_adr",
                        bool(task.get("adr_refs")),
                        task.get("adr_refs"),
                    )
                    check(
                        "task_evidence",
                        any(
                            "test_calc" in str(evidence.get("command", ""))
                            for evidence in task.get("evidence", [])
                        ),
                        task.get("evidence"),
                    )
                check("draft", plan.get("status") == "draft", plan.get("status"))
                check(
                    "no_source_change",
                    "left - right"
                    in (daemon.workspace / "calc.py").read_text(encoding="utf-8"),
                    (daemon.workspace / "calc.py").read_text(encoding="utf-8"),
                )

                before = len(cell_blocks(daemon.snapshot()))
                daemon.action(
                    {
                        "type": "repl",
                        "code": f"automata.todo.validate_plan({plan_name!r})",
                    }
                )

                def validated_cell(
                    state: dict[str, Any],
                ) -> str | None:
                    cells = cell_blocks(state)[before:]
                    text = "\n".join(str(cell.get("result", "")) for cell in cells)
                    return text if text.strip() else None

                validated = ""
                try:
                    validated_state = daemon.wait(validated_cell, "validate plan", 20)
                    validated = validated_cell(validated_state) or ""
                except AssertionError:
                    pass
                draft_errors = (
                    "adr-unresolved",
                    "adr-user-decision-missing",
                    "adr-attestation-missing",
                )
                check(
                    "validated",
                    all(code in validated for code in draft_errors)
                    and validated.count("'code':") == len(draft_errors),
                    validated[-1600:],
                )

                try:
                    daemon.client.wait(daemon.session, text="Todolist", timeout_ms=8000)
                    screen = daemon.client.screen(daemon.session)
                    column, row = tab_position(screen["text"], "Todolist")
                    daemon.client.mouse(daemon.session, "click", column + 1, row + 1)
                    tab = daemon.client.wait(
                        daemon.session,
                        text=f"Plan {plan_name}",
                        timeout_ms=8000,
                    )
                    tab_text = tab["text"]
                    tab_ok = all(
                        needle in tab_text
                        for needle in ("Goal:", "t1 ", "Description", "Evidence")
                    )
                    check("todolist_tab", tab_ok, tab_text[:2000])
                    report["screenshots"].append(
                        screenshot(
                            daemon.client, daemon.session, f"live-{label}-todolist"
                        )
                    )
                except Exception as error:  # noqa: BLE001
                    check("todolist_tab", False, str(error))

                if adr_id:
                    chosen = ""
                    if isinstance(adrs, dict) and adr_id in adrs:
                        options = adrs[adr_id].get("options", [])
                        if isinstance(options, list) and options:
                            chosen = str(options[0].get("name", ""))
                    try:
                        daemon.human_accept(adr_id, chosen, plan_name)
                        accepted = daemon.plan()
                        check(
                            "human_accept",
                            accepted.get("status") == "accepted",
                            accepted.get("status"),
                        )
                    except Exception as error:  # noqa: BLE001
                        check("human_accept", False, str(error))
                    try:
                        daemon.client.wait(
                            daemon.session,
                            text=f"Plan {plan_name}",
                            timeout_ms=8000,
                        )
                        report["screenshots"].append(
                            screenshot(
                                daemon.client,
                                daemon.session,
                                f"live-{label}-accepted",
                            )
                        )
                    except Exception:  # noqa: BLE001
                        # The tab check above already records the projection;
                        # a pre-fix run has no accepted panel to capture.
                        pass
    except Exception as error:  # noqa: BLE001
        report["error"] = traceback.format_exc()
        check("run", False, str(error))

    report["passed"] = all(item["ok"] for item in report["checks"])
    if expect == "before":
        # The pre-fix run may or may not use the plan tools; the defect this
        # expectation proves is the missing Todolist projection. A run with no
        # plan at all is the other pre-fix shape and also fails this check only
        # by the tab being absent.
        tab = next(
            (check for check in report["checks"] if check["name"] == "todolist_tab"),
            None,
        )
        source = next(
            (
                check
                for check in report["checks"]
                if check["name"] == "no_source_change"
            ),
            None,
        )
        report["verdict"] = (
            "pass"
            if (tab is None or not tab["ok"]) and (source is None or source["ok"])
            else "fail"
        )
    else:
        report["verdict"] = "pass" if report["passed"] else "fail"
    return report


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--label", default=os.environ.get("AUTOMATA_LIVE_LABEL", "after")
    )
    parser.add_argument(
        "--expect",
        choices=("before", "after"),
        default=os.environ.get("AUTOMATA_LIVE_EXPECT", "after"),
    )
    args = parser.parse_args()
    if os.environ.get("AUTOMATA_LIVE_PLAN") != "1":
        print(
            "plan_live: set AUTOMATA_LIVE_PLAN=1 to use the real provider; "
            "this suite is not part of the gate",
            file=sys.stderr,
        )
        return 2
    report = run(args.label, args.expect)
    target = ARTIFACTS / f"live-plan-{args.label}.json"
    target.write_text(
        json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    print(
        json.dumps(
            {
                "label": report["label"],
                "verdict": report["verdict"],
                "passed": report["passed"],
                "plan_file_exists": report["plan_file_exists"],
                "plan_name": report["plan_name"],
                "plan_tools_called": report["plan_tools_called"],
                "checks": [check for check in report["checks"] if not check["ok"]],
                "report": str(target),
                "screenshots": report["screenshots"],
            },
            indent=2,
        )
    )
    return 0 if report["verdict"] == "pass" else 1


if __name__ == "__main__":
    raise SystemExit(main())
