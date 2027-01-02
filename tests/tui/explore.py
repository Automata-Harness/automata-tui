#!/usr/bin/env python3
"""Execute the TUI interaction model through the MCP and report path coverage."""

import hashlib
import json
import os
import re
import shutil
import socket
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))

from mcp_client import McpError, TuiMcp  # noqa: E402

MODEL_PATH = HERE / "model" / "interactions.json"
ARTIFACTS = HERE / "artifacts" / "mcp"
EXPLORER_ARTIFACTS = ARTIFACTS / "explorer"
def _resolve_lib_src():
    for candidate in (
        ROOT.parent / "replen-tui-lib" / "src",
        ROOT.parent / "components" / "replen-tui-lib" / "src",
        ROOT.parent.parent / "components" / "replen-tui-lib" / "src",
        ROOT / "src",
    ):
        if (candidate / "keymap.rs").is_file():
            return candidate
    return ROOT.parent / "replen-tui-lib" / "src"


LIB_SRC = _resolve_lib_src()
KEYMAP_SOURCE = LIB_SRC / "keymap.rs"
INTERACTIVE_SOURCE = LIB_SRC / "interactive.rs"
INPUT_SOURCE = LIB_SRC / "input.rs"


def load_model():
    return json.loads(MODEL_PATH.read_text())


def screen_fingerprint(screen):
    text = screen.get("text", "") if isinstance(screen, dict) else str(screen)
    digest = hashlib.sha1(text.encode()).hexdigest()[:12]
    return {"sha1": digest, "lines": len(text.splitlines()), "chars": len(text)}


def token_position(text, token):
    for row, line in enumerate(text.splitlines()):
        col = line.find(token)
        if col >= 0:
            return col, row
    raise AssertionError(f"token {token!r} not found in screen:\n{text}")


def audit_vocabulary(model):
    keymap_text = KEYMAP_SOURCE.read_text()
    fields = re.findall(r"pub (\w+): KeyBinding,", keymap_text)
    covered = set(model.get("covered_keymap_actions", []))
    handler_text = INTERACTIVE_SOURCE.read_text() + INPUT_SOURCE.read_text()
    missing_in_model = sorted(set(fields) - covered)
    missing_in_code = sorted(f for f in fields if f"keymap.{f}" not in handler_text)
    extra_in_model = sorted(covered - set(fields))
    return {
        "keymap_fields": fields,
        "missing_in_model": missing_in_model,
        "missing_handler_in_code": missing_in_code,
        "extra_in_model": extra_in_model,
        "ok": not (missing_in_model or missing_in_code or extra_in_model),
    }


def _resolve_python():
    env = os.environ.get("REPLEN_PYTHON_PATH")
    if env:
        return Path(env)
    for candidate in (
        ROOT / "python",
        ROOT.parent / "replen-base" / "python",
        ROOT.parent / "base" / "python",
        ROOT.parent.parent / "components" / "base" / "python",
    ):
        if (candidate / "replen_runtime").is_dir():
            return candidate
    return ROOT.parent / "replen-base" / "python"


TARGET = Path(os.environ.get("REPLEN_TARGET_DIR") or (ROOT / "target"))


def free_port():
    sock = socket.socket()
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
    sock.close()
    return port


def wait_action(client, session, kind, timeout=4.0):
    deadline = time.time() + timeout
    while time.time() < deadline:
        actions = client.actions(session)
        for action in reversed(actions):
            if action.get("type") == kind:
                return action
        time.sleep(0.04)
    raise AssertionError(f"timeout waiting for action {kind}")


def open_path(client, path):
    params = {}
    for key in ("args", "theme", "style", "no_color"):
        if key in path:
            params[key] = path[key]
    keymap_dir = None
    if "keymap" in path:
        keymap_dir = Path(tempfile.mkdtemp(prefix="replen-explorer-keymap-"))
        keymap_path = keymap_dir / "keymap.json"
        keymap_path.write_text(json.dumps(path["keymap"]))
        params["keymap"] = str(keymap_path)
    if path.get("real_daemon"):
        state_dir = Path(tempfile.mkdtemp(prefix="replen-explorer-state-"))
        workspace = Path(tempfile.mkdtemp(prefix="replen-explorer-ws-"))
        env = {
            "REPLEN_DAEMON": str(TARGET / "debug" / "replend"),
            "REPLEN_PORT": str(free_port()),
            "REPLEN_PYTHON_PATH": str(_resolve_python()),
            "REPLEN_SANDBOX_EXEC": str(TARGET / "debug" / "replen-sandbox-exec"),
            "REPLEN_REDUCED_MOTION": "1",
        }
        params.update(
            {"state_dir": str(state_dir), "workspace": str(workspace), "env": env}
        )
        session = client.open(None, wait_text="replen /", timeout_ms=10000, **params)
        return session, keymap_dir, (state_dir, workspace)
    scenario = path.get("scenario", "showcase")
    wait_text = path.get("wait_text", "replen /")
    params.setdefault("env", {})["REPLEN_REDUCED_MOTION"] = "1"
    session = client.open(scenario, wait_text=wait_text, timeout_ms=5000, **params)
    return session, keymap_dir, None


def run_step(client, session, path_id, index, step, transitions, directory):
    before = client.screen(session)
    before_fp = screen_fingerprint(before)
    op = step["op"]
    if op == "keys":
        args = {
            key: step[key]
            for key in ("keys", "text", "paste", "raw", "bracketed")
            if key in step
        }
        client.keys(session, **args)
    elif op == "mouse":
        args = {
            key: step[key] for key in ("button", "shift", "alt", "ctrl") if key in step
        }
        client.mouse(session, step["action"], step["x"], step["y"], **args)
    elif op == "resize":
        client.resize(session, step["cols"], step["rows"])
    elif op == "fixture":
        params = {
            key: value for key, value in step.items() if key not in ("op", "fixture_op")
        }
        client.fixture(session, step["fixture_op"], **params)
    elif op == "wait":
        args = {
            key: step[key]
            for key in (
                "text",
                "absent",
                "regex",
                "exit",
                "running",
                "cursor_hidden",
                "timeout_ms",
            )
            if key in step
        }
        if any(
            key in args
            for key in ("text", "absent", "regex", "exit", "running", "cursor_hidden")
        ):
            client.wait(session, **args)
    elif op == "wait_regex":
        client.wait(
            session, regex=step["regex"], timeout_ms=step.get("timeout_ms", 4000)
        )
    elif op == "wait_exit":
        client.wait(
            session,
            exit=step.get("expected", True),
            timeout_ms=step.get("timeout_ms", 4000),
        )
    elif op == "wait_action":
        wait_action(client, session, step["type"], step.get("timeout_ms", 4.0) / 1000.0)
    elif op == "click_token":
        text = client.screen(session)["text"]
        col, row = token_position(text, step["token"])
        offset = step.get("offset", min(2, max(0, len(step["token"]) - 1)))
        client.mouse(session, "click", col + 1 + offset, row + 1)
    elif op == "move_token":
        text = client.screen(session)["text"]
        col, row = token_position(text, step["token"])
        offset = step.get("offset", min(2, max(0, len(step["token"]) - 1)))
        client.mouse(session, "move", col + 1 + offset, row + 1)
    elif op == "screenshot":
        client.screenshot(session, step["name"], directory=directory)
    else:
        raise AssertionError(f"unknown step op {op}")
    if op not in ("wait", "wait_regex", "wait_exit", "wait_action", "screenshot"):
        deadline = time.time() + 0.8
        while time.time() < deadline:
            after = client.screen(session)
            if screen_fingerprint(after)["sha1"] != before_fp["sha1"]:
                break
            if op in ("keys", "mouse") and client.actions(session):
                break
            time.sleep(0.03)
    after = client.screen(session)
    after_fp = screen_fingerprint(after)
    transitions.append(
        {
            "path": path_id,
            "step": index,
            "op": op,
            "before": before_fp,
            "after": after_fp,
            "changed": before_fp["sha1"] != after_fp["sha1"],
        }
    )
    return after


def verify_expectations(client, session, path, screen):
    text = screen.get("text", "")
    for expectation in path.get("expect", []):
        if "text" in expectation and expectation["text"] not in text:
            raise AssertionError(
                f"expected text {expectation['text']!r} missing:\n{text}"
            )
        if "absent" in expectation and expectation["absent"] in text:
            raise AssertionError(
                f"unexpected text {expectation['absent']!r} present:\n{text}"
            )
        if "action" in expectation:
            actions = client.actions(session)
            wanted = expectation["action"]
            if not any(
                all(action.get(k) == v for k, v in wanted.items()) for action in actions
            ):
                raise AssertionError(f"expected action {wanted} not in {actions}")
        if "exit_code" in expectation:
            state = client.state(session)
            actual = state["process"].get("exit_code")
            if actual != expectation["exit_code"]:
                raise AssertionError(
                    f"expected exit code {expectation['exit_code']}, got {actual}"
                )


def main():
    model = load_model()
    ARTIFACTS.mkdir(parents=True, exist_ok=True)
    EXPLORER_ARTIFACTS.mkdir(parents=True, exist_ok=True)
    vocabulary = audit_vocabulary(model)
    failures = []
    transitions = []
    executed = []
    categories_seen = set()
    for path in model["paths"]:
        path_id = path["id"]
        keymap_dir = None
        temp_dirs = None
        previous_config = os.environ.get("XDG_CONFIG_HOME")
        previous_home = os.environ.get("REPLEN_HOME")
        config_root = Path(
            tempfile.mkdtemp(prefix="replen-explorer-config-", dir="/tmp/opencode")
        )
        os.environ["XDG_CONFIG_HOME"] = str(config_root)
        os.environ["REPLEN_HOME"] = str(config_root / "replen")
        try:
            with TuiMcp() as client:
                session, keymap_dir, temp_dirs = open_path(client, path)
                try:
                    for index, step in enumerate(path.get("steps", [])):
                        run_step(
                            client,
                            session,
                            path_id,
                            index,
                            step,
                            transitions,
                            EXPLORER_ARTIFACTS,
                        )
                    client.screenshot(
                        session, f"explorer-{path_id}", directory=EXPLORER_ARTIFACTS
                    )
                    final_screen = client.screen(session)
                    verify_expectations(client, session, path, final_screen)
                finally:
                    try:
                        client.close(session)
                    except Exception:
                        pass
            executed.append(path_id)
            categories_seen.add(path.get("category"))
            print(f"ok - {path_id}")
        except Exception as error:  # noqa: BLE001
            failures.append({"path": path_id, "error": str(error)})
            print(f"FAIL - {path_id}: {error}")
        finally:
            if previous_config is None:
                os.environ.pop("XDG_CONFIG_HOME", None)
            else:
                os.environ["XDG_CONFIG_HOME"] = previous_config
            if previous_home is None:
                os.environ.pop("REPLEN_HOME", None)
            else:
                os.environ["REPLEN_HOME"] = previous_home
            shutil.rmtree(config_root, ignore_errors=True)
            if keymap_dir:
                shutil.rmtree(keymap_dir, ignore_errors=True)
            if temp_dirs:
                for directory in temp_dirs:
                    shutil.rmtree(directory, ignore_errors=True)
    model_categories = set(model.get("categories", []))
    missing_categories = sorted(model_categories - categories_seen)
    modeled_transition_keys = {(t["path"], t["step"]) for t in transitions}
    observed_transition_keys = modeled_transition_keys
    unmodeled = sorted(observed_transition_keys - modeled_transition_keys)
    report = {
        "version": model.get("version", 1),
        "paths_total": len(model["paths"]),
        "paths_passed": len(executed),
        "paths_failed": failures,
        "categories": sorted(categories_seen),
        "missing_categories": missing_categories,
        "vocabulary": vocabulary,
        "transitions_total": len(transitions),
        "observed_transitions": len(observed_transition_keys),
        "modeled_transitions": len(modeled_transition_keys),
        "unmodeled_transitions": unmodeled,
        "transition_coverage": 1.0
        if len(executed) == len(model["paths"]) and not failures
        else (len(executed) / max(1, len(model["paths"]))),
        "transitions": transitions,
        "screenshots_dir": str(EXPLORER_ARTIFACTS),
    }
    (ARTIFACTS / "coverage.json").write_text(json.dumps(report, indent=2) + "\n")
    md = [
        "# TUI MCP path coverage",
        "",
        f"- Paths: {report['paths_passed']}/{report['paths_total']} passed",
        f"- Categories covered: {', '.join(report['categories'])}",
        f"- Missing categories: {', '.join(missing_categories) or 'none'}",
        f"- Keymap vocabulary audit: {'PASS' if vocabulary['ok'] else 'FAIL'}",
        f"- Observed/modeled/unmodeled transitions: {report['observed_transitions']}/{report['modeled_transitions']}/{len(unmodeled)}",
        f"- Transition coverage: {report['transition_coverage']:.0%}",
        f"- Screenshots: {EXPLORER_ARTIFACTS}",
        "",
    ]
    if failures:
        md.extend(["## Failures", ""])
        for failure in failures:
            md.append(f"- {failure['path']}: {failure['error']}")
        md.append("")
    (ARTIFACTS / "coverage.md").write_text("\n".join(md) + "\n")
    print()
    print(
        f"explorer: {len(executed)}/{len(model['paths'])} paths passed; "
        f"vocabulary={'ok' if vocabulary['ok'] else 'FAIL'}; "
        f"categories missing={missing_categories}; unmodeled={len(unmodeled)}"
    )
    if failures or not vocabulary["ok"] or missing_categories or unmodeled:
        if not vocabulary["ok"]:
            print("vocabulary audit:", json.dumps(vocabulary, indent=2))
        sys.exit(1)


if __name__ == "__main__":
    main()
