#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Real-daemon plan/build agent scenarios driven through the TUI MCP.

The model is the only scripted component. The daemon, kernel, sandbox,
permissions, todo plan tools, plugin host and TUI are real. Each scenario
writes a todo plan file, simulates the human attestation/acceptance step, then
switches to the build agent, which claims the task, records evidence and
completes it.
"""

from __future__ import annotations

import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import traceback
import urllib.request
from pathlib import Path
from typing import Any, Self

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))

from mcp_client import McpError, TuiMcp
from scripted_model import Answer, Repl, ScriptedModel

ARTIFACTS = HERE / "artifacts" / "mcp" / "agents"
ARTIFACTS.mkdir(parents=True, exist_ok=True)

TARGET = Path(os.environ.get("AUTOMATA_TARGET_DIR") or (ROOT / "target"))
DAEMON = TARGET / "debug" / "automatad"
SANDBOX = TARGET / "debug" / "automata-sandbox-exec"
CLI = TARGET / "debug" / "automata"
PYTHON = Path(shutil.which("python3") or "/usr/bin/python3")
PROBE = Path(shutil.which("test") or "/usr/bin/test")

PLAN_PROMPT = "Plan the fixture task for the TUI agent test."
BUILD_PROMPT = "Implement the accepted task for the TUI agent test."
PLAN_PREFIX = "Plan the fixture task"
BUILD_PREFIX = "Implement the accepted task"

RUBRIC = {f"D{index}": 3 for index in range(1, 9)}


def _resolve_python() -> Path:
    env = os.environ.get("AUTOMATA_PYTHON_PATH")
    if env:
        return Path(env)
    for candidate in (
        ROOT / "python",
        ROOT.parent / "automata-base" / "python",
        ROOT.parent / "base" / "python",
        ROOT.parent.parent / "components" / "base" / "python",
    ):
        if (candidate / "automata_runtime").is_dir():
            return candidate
    return ROOT.parent / "automata-base" / "python"


PYTHON_PATH = _resolve_python()


def resolve_todo_tool() -> Path:
    for candidate in (
        ROOT.parent / "automata-repl-tool-todo",
        ROOT.parent / "repl-tools" / "todo",
        ROOT.parent.parent / "components" / "repl-tools" / "todo",
    ):
        if (candidate / "tool.toml").is_file() and (candidate / "plan.py").is_file():
            return candidate
    raise CannotRun(
        "cannot find the full todo REPL-Tool (automata-repl-tool-todo) beside the TUI repo"
    )


def assert_true(condition: object, message: str = "assertion failed") -> None:
    if not condition:
        raise AssertionError(message)


def assert_contains(text: str, needle: str, message: str | None = None) -> None:
    if needle not in text:
        raise AssertionError(message or f"expected {needle!r} in:\n{text}")


def assert_absent(text: str, needle: str, message: str | None = None) -> None:
    if needle in text:
        raise AssertionError(message or f"expected {needle!r} absent in:\n{text}")


def free_port() -> int:
    import socket

    sock = socket.socket()
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
    sock.close()
    return port


def wait_until(predicate, timeout: float = 20.0, label: str = "condition"):
    deadline = time.time() + timeout
    last: Any = None
    while time.time() < deadline:
        last = predicate()
        if last:
            return last
        time.sleep(0.05)
    raise AssertionError(f"timeout waiting for {label}; last={last!r}")


def wait_state(snapshot, predicate, label: str, timeout: float = 25.0):
    def check():
        state = snapshot()
        return state if predicate(state) else None

    return wait_until(check, timeout, label)


def blocks(state: dict[str, Any], kind: str) -> list[dict[str, Any]]:
    return [
        block
        for block in state.get("transcript", [])
        if isinstance(block, dict) and block.get("type") == kind
    ]


def user_texts(state: dict[str, Any]) -> list[str]:
    return [
        str(block.get("text", ""))
        for block in blocks(state, "user")
        if block.get("text")
    ]


def say_texts(state: dict[str, Any]) -> list[str]:
    return [
        str(block.get("text", ""))
        for block in blocks(state, "say")
        if block.get("text")
    ]


def cell_blocks(state: dict[str, Any]) -> list[dict[str, Any]]:
    return blocks(state, "cell")


def plan_json(state: dict[str, Any]) -> dict[str, Any]:
    for text in reversed(say_texts(state)):
        lines = text.strip().splitlines()
        while lines and lines[-1].strip().upper() in ("STOP", "EXIT", "QUIT", "DONE"):
            lines.pop()
        candidate = "\n".join(lines).strip()
        if not candidate.startswith("{"):
            continue
        try:
            value = json.loads(candidate)
        except json.JSONDecodeError:
            continue
        if isinstance(value, dict) and "steps" in value and "research" in value:
            return value
    raise AssertionError(
        f"no plan report JSON in transcript:\n{state.get('transcript')}"
    )


def tab_position(text: str, token: str) -> tuple[int, int]:
    for row, line in enumerate(text.splitlines()):
        if "Conversation" in line and token in line:
            return line.index(token), row
    raise AssertionError(f"tab {token!r} not found:\n{text}")


def screenshot(client: TuiMcp, session: str, name: str) -> str:
    shot = client.screenshot(session, name, directory=ARTIFACTS)
    return str(shot["artifacts"]["png"])


def provider_config(base_url: str) -> str:
    return (
        "schema_version = 1\n"
        "[providers.catalog.local-fixture]\n"
        'kind = "local"\n'
        f'base_url = "{base_url}"\n'
        'default_model = "fixture-model"\n'
        "[routing]\n"
        'approved = ["local-fixture"]\n'
        "[routing.roles]\n"
        'implementation = ["fixture-model"]\n'
        "[routing.models.fixture-model]\n"
        'provider = "local-fixture"\n'
        'model = "fixture-model"\n'
        "context = 65536\n"
        'cost = "low"\n'
        'languages = ["python"]\n'
        "vision = false\n"
        "max_size = 4\n"
    )


PERMISSIONS = (
    "[permissions]\n"
    'allow = ["model.call:*", "net.http:**", "fs.write:**", "fs.edit:**", '
    '"proc.exec:**", "proc.spawn:**"]\n'
)


def plan_cell_code(
    *,
    goal: str,
    success_criteria: list[str],
    adr_title: str,
    adr_context: str,
    affect: str,
    task_title: str,
    task_description: str,
    scope: list[str],
    deliverable: str,
    evidence_command: str,
    evidence_statement: str,
) -> str:
    return f"""
automata.todo.plan_set_meta(
    goal={goal!r},
    success_criteria={success_criteria!r},
    constraints=["Keep the change inside the fixture workspace."],
    plan="default",
)
adr = automata.todo.adr_add(
    title={adr_title!r},
    context={adr_context!r},
    drivers=["Traceable plan", "One small task"],
    options=[
        {{"name": "Apply the plan", "description": "Do the task.", "pros": ["Direct"], "cons": ["Needs review"]}},
        {{"name": "Do nothing", "description": "Leave the fixture unchanged.", "pros": ["No work"], "cons": ["No progress"]}},
    ],
    outcome={{"chosen_option": "Apply the plan", "justification": "The task is small and testable."}},
    consequences={{"good": ["The fixture changes as planned"], "bad": ["One review step"], "stakeholders": ["maintainers"]}},
    assumptions=[{{"statement": "The fixture is the only target", "verification": "The task scope names it"}}],
    revisit_triggers=["the fixture changes shape"],
    confirmation=["the evidence command passes"],
    affects=[{{"type": "path", "pattern": {affect!r}}}],
    reversibility="two-way-door",
    blast_radius="component",
    sources=[{{"identifier": "test:tui-agents", "accessed_at": "2026-12-28T00:00:00Z"}}],
    plan="default",
)
task = automata.todo.add_task(
    title={task_title!r},
    kind="implementation",
    description={task_description!r},
    scope={scope!r},
    deliverable={deliverable!r},
    evidence=[{{"kind": "command", "command": {evidence_command!r}, "statement": {evidence_statement!r}}}],
    adr_refs=[adr["id"]],
    size="S",
    plan="default",
)
result = automata.todo.validate_plan("default")
{{"adr": adr["id"], "task": task["id"], "hash": result["hash"], "ok": result["ok"], "errors": result["errors"]}}
"""


def plan_report(task_title: str, note: str) -> str:
    return json.dumps(
        {
            "steps": [{"title": task_title, "weight": 1}],
            "notes": note,
            "research": {
                "searches": [],
                "findings": [],
                "gaps": [],
                "skipped": "deterministic offline fixture",
            },
        },
        indent=2,
    )


def accept_code(
    adr_id: str = "ADR-001",
    chosen_option: str = "Apply the plan",
    plan_name: str = "default",
) -> str:
    return f"""
adr = automata.todo.adr_show({adr_id!r}, plan={plan_name!r})
automata.todo.adr_record_attestation(
    adr["id"],
    adr["hash"],
    "fresh-critic",
    [],
    [{chosen_option!r}],
    {RUBRIC!r},
    plan={plan_name!r},
)
automata.todo.adr_record_user_decision(
    adr["id"], {chosen_option!r}, "owner", "ask-1", plan={plan_name!r}
)
result = automata.todo.validate_plan({plan_name!r})
accepted = automata.todo.accept_plan({plan_name!r}, result["hash"], "owner", "accept-1")
{{"ok": result["ok"], "errors": result["errors"], "status": accepted["status"], "hash": accepted["hash"]}}
"""


def claim_code() -> str:
    return (
        'claim = automata.todo.claim_task("t1", ".", "main", plan="default")\n'
        '{"task": claim["id"], "status": claim["status"]}\n'
    )


def evidence_code(argv: list[str]) -> str:
    return f"""
result = ai.proc.run(argv={argv!r})
status = "passed" if result.get("exit_code") == 0 else "failed"
automata.todo.record_evidence(
    "t1",
    1,
    "test-sha",
    "e1",
    status,
    exit_code=result.get("exit_code"),
    output=(result.get("stdout", "") + result.get("stderr", "")),
    plan="default",
)
if status == "passed":
    automata.todo.complete_task("t1", "test-sha", plan="default")
{{"exit": result.get("exit_code"), "stdout": result.get("stdout", ""), "stderr": result.get("stderr", "")}}
"""


class RealDaemon:
    """One isolated real daemon and TUI session."""

    def __init__(
        self,
        name: str,
        model: ScriptedModel,
        files: dict[str, str],
        copies: list[tuple[Path, str]],
        *,
        provider_toml: str | None = None,
        credentials: Path | None = None,
        extra_env: dict[str, str] | None = None,
    ) -> None:
        self.name = name
        self.model = model
        self.files = files
        self.copies = copies
        self.provider_toml = provider_toml
        self.credentials = credentials
        self.extra_env = dict(extra_env or {})
        self.directory = Path(
            tempfile.mkdtemp(prefix=f"automata-agents-{name}-", dir="/tmp/opencode")
        )
        self.workspace = self.directory / "workspace"
        self.state_dir = self.directory / "state"
        self.config_home = self.directory / "config"
        self.global_home = self.config_home / "automata"
        self.client: TuiMcp | None = None
        self.session = ""
        self.url = ""
        self.pids: list[int] = []
        self.env: dict[str, str] = {}
        self._previous_env: dict[str, str | None] = {}

    def __enter__(self) -> Self:
        for key in ("XDG_CONFIG_HOME", "AUTOMATA_HOME"):
            self._previous_env[key] = os.environ.get(key)
        os.environ["XDG_CONFIG_HOME"] = str(self.config_home)
        os.environ["AUTOMATA_HOME"] = str(self.global_home)
        self.global_home.mkdir(parents=True, exist_ok=True)
        if self.provider_toml is not None:
            (self.global_home / "config.toml").write_text(
                self.provider_toml, encoding="utf-8"
            )
        else:
            (self.global_home / "config.toml").write_text(
                provider_config(self.model.base_url), encoding="utf-8"
            )
        (self.global_home / "permissions.toml").write_text(
            PERMISSIONS, encoding="utf-8"
        )
        if self.credentials is not None:
            target = self.global_home / "credentials.toml"
            shutil.copy2(self.credentials, target)
            target.chmod(0o600)
        self.workspace.mkdir(parents=True, exist_ok=True)
        self.state_dir.mkdir(parents=True, exist_ok=True)
        (self.workspace / ".automata").mkdir(parents=True, exist_ok=True)
        (self.workspace / ".automata" / "plugins").mkdir(parents=True, exist_ok=True)
        (self.workspace / ".automata" / "workspace.toml").write_text(
            'version = "1.0"\n'
            "[workspace]\n"
            f'name = "{self.name}"\n'
            f'state_dir = "{self.state_dir}"\n',
            encoding="utf-8",
        )
        for relative, text in self.files.items():
            path = self.workspace / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
        for source, relative in self.copies:
            target = self.workspace / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(source, target)
        todo_tool = self.workspace / ".automata" / "tools" / "todo"
        todo_tool.mkdir(parents=True, exist_ok=True)
        source = resolve_todo_tool()
        for name in ("tool.toml", "plan.py", "todo.py"):
            shutil.copy2(source / name, todo_tool / name)
        trust = subprocess.run(
            [
                str(CLI),
                "trust",
                "accept",
                "repl-tool:todo@.automata/tools/todo/tool.toml",
                "--root",
                str(self.workspace),
            ],
            capture_output=True,
            check=False,
            text=True,
            timeout=30,
            env=os.environ.copy(),
        )
        if trust.returncode != 0:
            raise RuntimeError(
                f"trusting the todo tool failed: {trust.stdout}\n{trust.stderr}"
            )
        self.env = {
            "AUTOMATA_DAEMON": str(DAEMON),
            "AUTOMATA_PORT": str(free_port()),
            "AUTOMATA_PYTHON_PATH": str(PYTHON_PATH),
            "AUTOMATA_SANDBOX_EXEC": str(SANDBOX),
            "AUTOMATA_REDUCED_MOTION": "1",
        }
        self.env.update(self.extra_env)
        self._start_tui()
        return self

    def _start_tui(self) -> None:
        self.client = TuiMcp()
        opened = self.client.tool(
            "tui_open",
            {
                "state_dir": str(self.state_dir),
                "workspace": str(self.workspace),
                "env": self.env,
                "cols": 150,
                "rows": 42,
            },
        )
        self.session = opened["session_id"]
        self.client.wait(self.session, text="automata /", timeout_ms=15000)
        info = json.loads((self.state_dir / "server.json").read_text(encoding="utf-8"))
        self.url = info["url"]
        self.pids.append(int(info["pid"]))

    def stop(self) -> None:
        if self.client is not None:
            self.client.terminate()
            self.client = None
        for pid in self.pids:
            try:
                os.kill(pid, signal.SIGTERM)
            except OSError:
                pass
        deadline = time.time() + 5.0
        for pid in self.pids:
            while time.time() < deadline:
                try:
                    os.kill(pid, 0)
                except OSError:
                    break
                time.sleep(0.05)
        self.pids.clear()

    def restart(self) -> None:
        self.stop()
        self.env["AUTOMATA_PORT"] = str(free_port())
        self._start_tui()

    def __exit__(self, *_exc: object) -> None:
        self.stop()
        for key, value in self._previous_env.items():
            if value is None:
                os.environ.pop(key, None)
            else:
                os.environ[key] = value
        shutil.rmtree(self.directory, ignore_errors=True)

    def snapshot(self) -> dict[str, Any]:
        with urllib.request.urlopen(self.url + "/api/state", timeout=5) as response:
            return json.loads(response.read())

    def tui_snapshot(self) -> dict[str, Any]:
        request = urllib.request.Request(
            self.url + "/api/tui/state",
            headers={"X-Automata-Surface": "tui"},
        )
        with urllib.request.urlopen(request, timeout=5) as response:
            return json.loads(response.read())

    def action(self, action: dict[str, Any]) -> dict[str, Any]:
        request = urllib.request.Request(
            self.url + "/api/action",
            data=json.dumps(action).encode(),
            headers={"Content-Type": "application/json", "X-Automata-UI": "1"},
            method="POST",
        )
        with urllib.request.urlopen(request, timeout=30) as response:
            return json.loads(response.read())

    def wait(self, predicate, label: str, timeout: float = 30.0, snapshot=None):
        return wait_state(snapshot or self.snapshot, predicate, label, timeout)

    def submit(self, prompt: str, timeout: float = 60) -> dict[str, Any]:
        before = self.snapshot()
        count = len([text for text in user_texts(before) if text == prompt])
        self.client.keys(self.session, text=prompt)
        marker = prompt if len(prompt) <= 48 else prompt[:48]
        self.client.wait(self.session, text=marker, timeout_ms=5000)
        self.client.keys(self.session, keys=["enter"])

        prefix = prompt if len(prompt) <= 48 else prompt[:48]

        def done(state):
            seen = len(
                [
                    text
                    for text in user_texts(state)
                    if text == prompt or text.startswith(prefix)
                ]
            )
            if seen > count and state.get("status") in ("complete", "stopped"):
                return state
            return None

        return self.wait(done, f"prompt {prompt[:48]}", timeout)

    def switch_agent(self, agent: str) -> None:
        current = self.snapshot().get("session", {}).get("agent")
        if current == agent:
            return
        self.client.keys(self.session, keys=["shift+tab"])
        label = "build" if agent == "implementer" else agent
        self.client.wait(self.session, text=f"{label} \u25be", timeout_ms=6000)
        self.wait(
            lambda state: (
                state if state.get("session", {}).get("agent") == agent else None
            ),
            f"agent {agent}",
        )

    def human_accept(
        self,
        adr_id: str = "ADR-001",
        chosen_option: str = "Apply the plan",
        plan_name: str = "default",
    ) -> dict[str, Any]:
        before = len(cell_blocks(self.snapshot()))
        self.action(
            {
                "type": "repl",
                "code": accept_code(adr_id, chosen_option, plan_name),
            }
        )

        def done(state):
            if len(cell_blocks(state)) > before and state.get("status") in (
                "complete",
                "stopped",
                "idle",
            ):
                return state
            return None

        return self.wait(done, "human accept", 40)

    @property
    def plan_path(self) -> Path:
        return self.workspace / ".automata" / "plans" / "default.json"

    def plan(self) -> dict[str, Any]:
        return json.loads(self.plan_path.read_text(encoding="utf-8"))

    def save_plan(self, name: str) -> str:
        target = ARTIFACTS / f"{name}-plan.json"
        shutil.copy2(self.plan_path, target)
        return str(target)


class CannotRun(RuntimeError):
    """The suite cannot run because a required fixture or binary is missing."""


PLUGIN_SOURCE_MANIFEST = """name = "example-command"
version = "0.1.0"
description = "Example command plugin staged for the TUI agent test."
entry = "example-command"
manifest_version = 2

[runtime]
capabilities = ["tool:register", "command:register", "interceptor:register"]

[ui.tui]
capabilities = ["ui:pane", "ui:keys"]

[ui.web]
capabilities = ["ui:pane", "ui:keys"]
"""

PLUGIN_INSTALLED_MANIFEST = """name = "example-command"
version = "0.1.0"
description = "Example command plugin installed by the TUI build agent."
entry = "example-command"
manifest_version = 2

[runtime]
capabilities = ["tool:register", "command:register", "interceptor:register"]

[ui.tui]
capabilities = ["ui:pane", "ui:keys"]

[ui.web]
capabilities = ["ui:pane", "ui:keys"]
"""


def assert_clean(client: TuiMcp, session: str) -> None:
    text = client.screen(session)["text"]
    for bad in ("unknown action", "unknown_action", "kernel.not_running"):
        assert_true(bad not in text, f"TUI error banner {bad!r}:\n{text}")
    assert_true(
        not any(line.lstrip().startswith("! ") for line in text.splitlines()),
        f"TUI error banner:\n{text}",
    )


def request_report(
    model: ScriptedModel, role: str, prompt: str
) -> list[dict[str, Any]]:
    return [
        {
            "role": record.role,
            "system": record.system,
            "user": record.user,
            "tool_results": [item[:1200] for item in record.tool_results],
            "reply": record.reply,
            "system_checks": record.system_checks,
        }
        for record in model.requests_for(role, prompt)
    ]


def scenario_code_fix() -> dict[str, Any]:
    name = "code-fix"
    task_title = "Fix the calc fixture so its unittest passes"
    model = ScriptedModel(title="Fix the calc fixture").start()
    try:
        model.add(
            "plan",
            PLAN_PREFIX,
            [
                Repl(
                    'readme = ai.fs.read(path="README.md")\n'
                    'calc = ai.fs.read(path="calc.py")\n'
                    'test = ai.fs.read(path="test_calc.py")\n'
                    "[readme, calc, test]\n"
                ),
                Repl(
                    'ai.fs.edit(path="calc.py", find="return left - right", '
                    'replace="return left + right")\n'
                ),
                Repl(
                    plan_cell_code(
                        goal="Fix calc.py so the fixture test passes.",
                        success_criteria=[
                            "calc.add(2, 3) returns 5",
                            "python3 -m unittest -q test_calc.py exits 0",
                        ],
                        adr_title="Fix the fixture with one testable change",
                        adr_context="The fixture test fails because calc.add subtracts.",
                        affect="calc.py",
                        task_title=task_title,
                        task_description="Change calc.add to add its two arguments.",
                        scope=["calc.py"],
                        deliverable="calc.py passes test_calc.py",
                        evidence_command=f"{PYTHON} -m unittest -q test_calc.py",
                        evidence_statement="the fixture unittest passes",
                    )
                ),
                Answer(
                    plan_report(
                        task_title,
                        "Drafted the plan; the ADR still needs the human's "
                        "fresh-context attestation and decision.",
                    )
                    + "\n\nSTOP"
                ),
            ],
        )
        model.add(
            "implementer",
            BUILD_PREFIX,
            [
                Repl(claim_code()),
                Repl(
                    'ai.fs.edit(path="calc.py", find="return left - right", '
                    'replace="return left + right")\n'
                ),
                Repl(
                    evidence_code([str(PYTHON), "-m", "unittest", "-q", "test_calc.py"])
                ),
                Answer(
                    "Fixed calc.py: add now returns left + right, and the fixture "
                    "unittest passed. The plan task is complete.\n\nSTOP"
                ),
            ],
        )
        files = {
            "README.md": (
                "# Agent fixture\n\n"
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
        with RealDaemon(name, model, files, []) as daemon:
            initial = daemon.client.screen(daemon.session)
            tab_line = next(
                (
                    line
                    for line in initial["text"].splitlines()
                    if "Conversation" in line
                ),
                "",
            )
            assert_absent(
                tab_line, "Todolist", "an empty todolist tab must stay hidden"
            )
            daemon.switch_agent("plan")
            plan_state = daemon.submit(PLAN_PROMPT)
            daemon.client.wait(daemon.session, text=task_title, timeout_ms=8000)
            report_json = plan_json(plan_state)
            assert_true(report_json["steps"][0]["title"] == task_title, report_json)
            plan = daemon.plan()
            assert_true(plan["status"] == "draft", plan["status"])
            adr_id = next(iter(plan["adrs"]))
            task_id = next(iter(plan["items"]))
            assert_true(task_id == "t1", task_id)
            draft_errors = model.tool_results_for("plan", PLAN_PREFIX)
            assert_true(
                any("adr-attestation-missing" in item for item in draft_errors),
                "the plan agent must leave the ADR unattested for the human",
            )
            plan_cells = cell_blocks(plan_state)
            plan_code = "\n".join(str(cell.get("code", "")) for cell in plan_cells)
            for tool in ("plan_set_meta", "adr_add", "add_task", "validate_plan"):
                assert_contains(plan_code, tool, f"the plan agent did not call {tool}")
            plan_result = "\n".join(str(cell.get("result", "")) for cell in plan_cells)
            for code in (
                "adr-attestation-missing",
                "adr-user-decision-missing",
                "adr-unresolved",
            ):
                assert_contains(plan_result, code, f"the draft did not report {code}")
            daemon.client.wait(daemon.session, text="Todolist", timeout_ms=8000)
            assert_true(
                (daemon.workspace / "calc.py").read_text().count("left - right") == 1
            )
            plan_shot = screenshot(daemon.client, daemon.session, f"{name}-plan")
            assert_clean(daemon.client, daemon.session)
            daemon.human_accept(adr_id)
            plan = daemon.plan()
            assert_true(plan["status"] == "accepted", plan["status"])
            accepted_shot = screenshot(
                daemon.client, daemon.session, f"{name}-accepted"
            )
            accepted = daemon.client.wait(
                daemon.session, text="Todolist", timeout_ms=8000
            )
            column, row = tab_position(accepted["text"], "Todolist")
            daemon.client.mouse(daemon.session, "click", column + 1, row + 1)
            todolist = daemon.client.wait(
                daemon.session, text="Plan default", timeout_ms=8000
            )
            for expected in (
                "Plan default",
                "Goal:",
                "t1 ",
                task_title[:20],
                "Description",
                "Evidence",
                "ADR-001",
            ):
                assert_contains(
                    todolist["text"],
                    expected,
                    f"the todolist panel is missing {expected!r}",
                )
            assert_clean(daemon.client, daemon.session)
            todolist_shot = screenshot(
                daemon.client, daemon.session, f"{name}-todolist"
            )
            daemon.client.resize(daemon.session, 80, 24)
            narrow = daemon.client.wait(
                daemon.session, text="Todolist", timeout_ms=8000
            )
            assert_contains(narrow["text"], "Todolist")
            assert_contains(narrow["text"], "t1 ")
            assert_clean(daemon.client, daemon.session)
            narrow_shot = screenshot(
                daemon.client, daemon.session, f"{name}-todolist-80x24"
            )
            daemon.client.resize(daemon.session, 150, 42)
            daemon.client.keys(daemon.session, keys=["alt+1"])
            daemon.client.wait(
                daemon.session, text="Message the agent", timeout_ms=5000
            )
            daemon.switch_agent("implementer")
            build_state = daemon.submit(BUILD_PROMPT)
            daemon.client.wait(daemon.session, text="Fixed calc.py", timeout_ms=8000)
            build_shot = screenshot(daemon.client, daemon.session, f"{name}-build")
            assert_clean(daemon.client, daemon.session)
            plan = daemon.plan()
            item = plan["items"]["t1"]
            assert_true(plan["status"] == "accepted", plan["status"])
            assert_true(
                item["status"] == "done",
                json.dumps(
                    {
                        "item": item,
                        "cells": [
                            {
                                "state": cell.get("state"),
                                "code": cell.get("code", "")[:160],
                                "result": cell.get("result", "")[:2000],
                            }
                            for cell in cell_blocks(build_state)
                        ],
                    },
                    indent=2,
                ),
            )
            records = item.get("evidence_records", [])
            assert_true(
                any(
                    record.get("check_id") == "e1"
                    and record.get("status") == "passed"
                    and record.get("exit_code") == 0
                    for record in records
                ),
                f"missing passing evidence: {records}",
            )
            calc = (daemon.workspace / "calc.py").read_text()
            assert_contains(calc, "return left + right")
            cells = cell_blocks(build_state)
            assert_true(
                any(cell.get("state") == "ok" for cell in cells),
                f"no successful build cell: {cells}",
            )
            plan_file = daemon.save_plan(name)
            plan_requests = request_report(model, "plan", PLAN_PREFIX)
            build_requests = request_report(model, "implementer", BUILD_PREFIX)
            assert_true(
                plan_requests
                and "automata-prompt role=plan" in plan_requests[0]["system"]
                and "# Plan agent" in plan_requests[0]["system"],
                plan_requests[0]["system"] if plan_requests else "no plan request",
            )
            checks = plan_requests[0]["system_checks"]
            for check in (
                "plan_prompt",
                "plan_workflow",
                "plan_accept_rule",
                "todo_prompt",
            ):
                assert_true(
                    checks.get(check),
                    f"the plan request is missing {check}: {checks}",
                )
            assert_true(
                build_requests
                and "automata-prompt role=implementer" in build_requests[0]["system"]
                and "# Implementer" in build_requests[0]["system"],
                build_requests[0]["system"] if build_requests else "no build request",
            )
            assert_contains(
                build_requests[0]["user"], "Plan (plan) to Build (implementer)"
            )
            assert_true(not model.unexpected, str(model.unexpected))
            assert_true(
                plan["adrs"][adr_id]["user_decision"]["chosen_option"]
                == "Apply the plan",
                plan["adrs"][adr_id],
            )
            return {
                "name": name,
                "passed": True,
                "screenshots": [
                    plan_shot,
                    accepted_shot,
                    todolist_shot,
                    narrow_shot,
                    build_shot,
                ],
                "plan_file": plan_file,
                "plan_status": plan["status"],
                "task": item,
                "calc": calc,
                "requests": plan_requests + build_requests,
            }
    finally:
        model.stop()


def scenario_plugin() -> dict[str, Any]:
    name = "plugin"
    fixtures = os.environ.get("AUTOMATA_AGENT_FIXTURES")
    if not fixtures:
        raise CannotRun("AUTOMATA_AGENT_FIXTURES is not set; run bash tests/tui/mcp.sh")
    fixture_root = Path(fixtures) / "example-command"
    fixture_binary = fixture_root / "example-command"
    if not fixture_binary.is_file():
        raise CannotRun(f"missing plugin fixture {fixture_binary}")
    task_title = "Install the example-command plugin in the workspace"
    model = ScriptedModel(title="Install the example plugin").start()
    try:
        model.add(
            "plan",
            PLAN_PREFIX,
            [
                Repl(
                    'readme = ai.fs.read(path="README.md")\n'
                    'manifest = ai.fs.read(path=".fixture/example-command/plugin.toml")\n'
                    "[readme, manifest]\n"
                ),
                Repl(
                    'ai.fs.write(path=".automata/plugins/example-command/plugin.toml", '
                    'text="the plan agent must not install the plugin")\n'
                ),
                Repl(
                    plan_cell_code(
                        goal="Install the prebuilt example-command plugin.",
                        success_criteria=[
                            ".automata/plugins/example-command/plugin.toml exists",
                            "the plugin executable is present and executable",
                            "the daemon lists example-command after a restart",
                        ],
                        adr_title="Install a prebuilt plugin instead of compiling in the sandbox",
                        adr_context=(
                            "The example plugin is prebuilt by the TUI gate; compiling Go "
                            "inside the kernel sandbox is slow and toolchain-dependent."
                        ),
                        affect=".automata/plugins/example-command",
                        task_title=task_title,
                        task_description=(
                            "Write the plugin manifest and move the prebuilt executable "
                            "into .automata/plugins/example-command."
                        ),
                        scope=[".automata/plugins/example-command"],
                        deliverable="the example-command plugin is installed",
                        evidence_command=(
                            f"{PROBE} -x .automata/plugins/example-command/example-command"
                        ),
                        evidence_statement="the plugin executable is present and executable",
                    )
                ),
                Answer(
                    plan_report(
                        task_title,
                        "Drafted the install plan; a human must attest the ADR and accept it.",
                    )
                    + "\n\nSTOP"
                ),
            ],
        )
        model.add(
            "implementer",
            BUILD_PREFIX,
            [
                Repl(claim_code()),
                Repl(
                    "manifest = " + repr(PLUGIN_INSTALLED_MANIFEST) + "\n"
                    'ai.fs.write(path=".automata/plugins/example-command/plugin.toml", '
                    "text=manifest)\n"
                    'move = ai.proc.run(argv=["/usr/bin/mv", '
                    '".fixture/example-command/example-command", '
                    '".automata/plugins/example-command/example-command"])\n'
                    '{"manifest": ".automata/plugins/example-command/plugin.toml", '
                    '"move_exit": move.get("exit_code")}\n'
                ),
                Repl(
                    evidence_code(
                        [
                            str(PROBE),
                            "-x",
                            ".automata/plugins/example-command/example-command",
                        ]
                    )
                ),
                Answer(
                    "Installed example-command under .automata/plugins. The plan "
                    "task is complete; the plugin is available to the daemon.\n\nSTOP"
                ),
            ],
        )
        files = {
            "README.md": (
                "# Plugin fixture\n\n"
                "Install the prebuilt example-command plugin from .fixture/example-command.\n"
                "Write the manifest, move the executable, and restart the daemon to load it.\n"
            ),
            ".fixture/example-command/plugin.toml": PLUGIN_SOURCE_MANIFEST,
        }
        with RealDaemon(
            name,
            model,
            files,
            [(fixture_binary, ".fixture/example-command/example-command")],
        ) as daemon:
            daemon.switch_agent("plan")
            daemon.submit(PLAN_PROMPT)
            daemon.client.wait(daemon.session, text=task_title, timeout_ms=8000)
            plan = daemon.plan()
            assert_true(plan["status"] == "draft", plan["status"])
            adr_id = next(iter(plan["adrs"]))
            assert_true(
                not (daemon.workspace / ".automata/plugins/example-command").exists(),
                "the plan agent installed the plugin",
            )
            assert_clean(daemon.client, daemon.session)
            plan_shot = screenshot(daemon.client, daemon.session, f"{name}-plan")
            daemon.human_accept(adr_id)
            assert_true(daemon.plan()["status"] == "accepted")
            daemon.switch_agent("implementer")
            build_state = daemon.submit(BUILD_PROMPT)
            daemon.client.wait(
                daemon.session, text="Installed example-command", timeout_ms=8000
            )
            plugin_dir = daemon.workspace / ".automata" / "plugins" / "example-command"
            manifest_path = plugin_dir / "plugin.toml"
            binary_path = plugin_dir / "example-command"
            assert_true(manifest_path.is_file(), "plugin manifest missing")
            assert_true(
                binary_path.is_file(),
                json.dumps(
                    [
                        {
                            "state": cell.get("state"),
                            "code": cell.get("code", "")[:300],
                            "result": cell.get("result", "")[:2000],
                        }
                        for cell in cell_blocks(build_state)
                    ],
                    indent=2,
                ),
            )
            assert_true(
                os.access(binary_path, os.X_OK), "plugin executable is not executable"
            )
            assert_contains(
                manifest_path.read_text(), "installed by the TUI build agent"
            )
            empty_bundle = daemon.directory / "no-bundled-plugins"
            empty_bundle.mkdir(parents=True, exist_ok=True)
            validate_env = os.environ.copy()
            validate_env["AUTOMATA_BUNDLED_PLUGINS"] = str(empty_bundle)
            validation = subprocess.run(
                [
                    str(CLI),
                    "extensions",
                    "plugins",
                    "validate",
                    "--root",
                    str(daemon.workspace),
                ],
                capture_output=True,
                check=False,
                text=True,
                timeout=30,
                env=validate_env,
            )
            assert_true(
                validation.returncode == 0,
                f"plugin validate failed: {validation.stdout}\n{validation.stderr}",
            )
            assert_true(
                "ok\texample-command" in validation.stdout,
                validation.stdout,
            )
            daemon.restart()
            try:
                state = daemon.wait(
                    lambda snap: (
                        snap
                        if any(
                            plugin.get("name") == "example-command"
                            for plugin in snap.get("integrations", {}).get(
                                "plugins", []
                            )
                        )
                        and any(
                            command.get("id") == "example-command.hello"
                            and command.get("slash") == "/hello"
                            for command in snap.get("plugin_commands", [])
                        )
                        else None
                    ),
                    "example-command listed by the daemon with its slash command",
                    30,
                    snapshot=daemon.tui_snapshot,
                )
            except AssertionError as error:
                snap = daemon.tui_snapshot()
                log = daemon.state_dir / "daemon.log"
                raise AssertionError(
                    f"{error}; integrations={snap.get('integrations')}; "
                    f"plugin_commands={snap.get('plugin_commands')}; "
                    f"plugin_projections={snap.get('plugin_projections')}; "
                    f"daemon_log={log.read_text() if log.exists() else ''}"
                ) from None
            assert_true(
                any(
                    plugin.get("name") == "example-command"
                    and plugin.get("state") in ("running", "active")
                    for plugin in state["integrations"]["plugins"]
                ),
                state["integrations"]["plugins"],
            )
            daemon.client.keys(daemon.session, keys=["alt+1"])
            daemon.client.wait(
                daemon.session, text="Message the agent", timeout_ms=5000
            )
            text = daemon.client.screen(daemon.session)["text"]
            column, row = tab_position(text, "Plugins")
            daemon.client.mouse(daemon.session, "click", column + 1, row + 1)
            daemon.client.wait(
                daemon.session,
                text="Plugin activity, registered plugins",
                timeout_ms=8000,
            )
            daemon.client.wait(daemon.session, text="example-command", timeout_ms=8000)
            plugin_shot = screenshot(daemon.client, daemon.session, f"{name}-tab")
            daemon.client.keys(daemon.session, keys=["alt+1"])
            daemon.client.wait(
                daemon.session, text="Message the agent", timeout_ms=5000
            )
            invoked = False
            for _ in range(20):
                daemon.client.keys(daemon.session, keys=["ctrl+u"])
                daemon.client.keys(daemon.session, text="/hello")
                try:
                    daemon.client.wait(daemon.session, text="Say hello", timeout_ms=800)
                except McpError:
                    time.sleep(0.25)
                    continue
                daemon.client.keys(daemon.session, keys=["enter"])
                daemon.client.wait(
                    daemon.session, text="example hello", timeout_ms=10000
                )
                invoked = True
                break
            assert_true(
                invoked,
                "plugin slash command never appeared in the TUI menu:\n"
                + daemon.client.screen(daemon.session)["text"],
            )
            command_shot = screenshot(daemon.client, daemon.session, f"{name}-command")
            daemon.client.keys(daemon.session, keys=["esc"])
            daemon.client.wait(daemon.session, absent="example hello", timeout_ms=5000)
            assert_clean(daemon.client, daemon.session)
            plan = daemon.plan()
            item = plan["items"]["t1"]
            assert_true(plan["status"] == "accepted", plan["status"])
            assert_true(item["status"] == "done", item["status"])
            records = item.get("evidence_records", [])
            assert_true(
                any(
                    record.get("check_id") == "e1"
                    and record.get("status") == "passed"
                    and record.get("exit_code") == 0
                    for record in records
                ),
                f"missing passing evidence: {records}",
            )
            plan_file = daemon.save_plan(name)
            plan_requests = request_report(model, "plan", PLAN_PREFIX)
            build_requests = request_report(model, "implementer", BUILD_PREFIX)
            assert_true(
                plan_requests
                and "automata-prompt role=plan" in plan_requests[0]["system"]
                and "# Plan agent" in plan_requests[0]["system"],
                plan_requests[0]["system"] if plan_requests else "no plan request",
            )
            assert_true(
                build_requests
                and "automata-prompt role=implementer" in build_requests[0]["system"]
                and "# Implementer" in build_requests[0]["system"],
                build_requests[0]["system"] if build_requests else "no build request",
            )
            assert_true(not model.unexpected, str(model.unexpected))
            return {
                "name": name,
                "passed": True,
                "screenshots": [plan_shot, plugin_shot, command_shot],
                "plan_file": plan_file,
                "plan_status": plan["status"],
                "task": item,
                "plugin": {
                    "manifest": manifest_path.read_text(),
                    "binary": str(binary_path),
                    "validate_exit": validation.returncode,
                },
                "requests": plan_requests + build_requests,
            }
    finally:
        model.stop()


def main() -> int:
    scenarios = [
        ("code-fix", scenario_code_fix),
        ("plugin", scenario_plugin),
    ]
    reports: list[dict[str, Any]] = []
    failures: list[dict[str, Any]] = []
    cannot_run: list[str] = []
    started = time.time()
    for index, (name, scenario) in enumerate(scenarios, start=1):
        print(f"# scenario {index}/{len(scenarios)}: {name}", flush=True)
        try:
            report = scenario()
            reports.append(report)
            print(f"ok {len(reports)} - {name}", flush=True)
        except CannotRun as error:
            cannot_run.append(f"{name}: {error}")
            print(f"cannot run - {name}: {error}", flush=True)
        except Exception as error:  # noqa: BLE001
            trace = traceback.format_exc()
            failures.append({"name": name, "error": str(error), "traceback": trace})
            print(f"not ok - {name}: {error}", flush=True)
            print(trace, flush=True)
    total = len(scenarios)
    passed = len(reports)
    report = {
        "total": total,
        "passed": passed,
        "failed": len(failures),
        "cannot_run": cannot_run,
        "duration_ms": int((time.time() - started) * 1000),
        "scenarios": reports,
        "failures": failures,
        "screenshots": [
            shot for scenario in reports for shot in scenario.get("screenshots", [])
        ],
    }
    (ARTIFACTS / "report.json").write_text(
        json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    (ARTIFACTS / "requests.json").write_text(
        json.dumps(
            {scenario["name"]: scenario.get("requests", []) for scenario in reports},
            indent=2,
            sort_keys=True,
        )
        + "\n",
        encoding="utf-8",
    )
    if cannot_run:
        print("agents: cannot run: " + "; ".join(cannot_run), flush=True)
        return 2
    if failures:
        print(f"agents: {passed}/{total} scenarios passed", flush=True)
        return 1
    print(
        f"agents: {passed}/{total} scenarios passed in {report['duration_ms']} ms",
        flush=True,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
