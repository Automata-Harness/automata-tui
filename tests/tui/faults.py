#!/usr/bin/env python3
"""Fault-injection campaign: assert the MCP oracle catches each injected defect.

The TUI exposes test-only hooks through AUTOMATA_TUI_FAULT in debug builds.
Every fault here must make its oracle fail; a surviving fault is a missing
assertion and fails this script.
"""

import json
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))

from mcp_client import TuiMcp  # noqa: E402

ARTIFACTS = HERE / "artifacts" / "mcp"
ARTIFACTS.mkdir(parents=True, exist_ok=True)


def wait_action(client, session, predicate, timeout=1.2):
    deadline = time.time() + timeout
    while time.time() < deadline:
        for action in client.actions(session):
            if predicate(action):
                return action
        time.sleep(0.04)
    raise AssertionError("expected action not recorded")


def oracle_drop_key(client):
    session = client.open("empty", env={"AUTOMATA_TUI_FAULT": "drop-key"})
    try:
        client.keys(session, text="fault-probe")
        client.wait(session, text="fault-probe▏", timeout_ms=1000)
    finally:
        try:
            client.close(session)
        except Exception:
            pass


def oracle_stale_frame(client):
    session = client.open("empty", env={"AUTOMATA_TUI_FAULT": "stale-frame"})
    try:
        client.keys(session, text="fault-probe")
        client.wait(session, text="fault-probe▏", timeout_ms=1000)
    finally:
        try:
            client.close(session)
        except Exception:
            pass


def oracle_skip_clear(client):
    session = client.open("empty", env={"AUTOMATA_TUI_FAULT": "skip-clear"})
    try:
        state = client.state(session)
        assert state["raw_has_clear"], "first frame must clear the screen"
    finally:
        try:
            client.close(session)
        except Exception:
            pass


def oracle_newline_frame(client):
    session = client.open("empty", env={"AUTOMATA_TUI_FAULT": "newline-frame"})
    try:
        state = client.state(session)
        assert not state["raw_has_newline"], "raw frames must not contain newline"
    finally:
        try:
            client.close(session)
        except Exception:
            pass


def oracle_swallow_submit(client):
    session = client.open("empty", env={"AUTOMATA_TUI_FAULT": "swallow-submit"})
    try:
        client.keys(session, text="send me")
        client.keys(session, keys=["enter"])
        wait_action(client, session, lambda action: action.get("type") == "submit")
    finally:
        try:
            client.close(session)
        except Exception:
            pass


def oracle_wrong_action(client):
    session = client.open("showcase", env={"AUTOMATA_TUI_FAULT": "wrong-action"})
    try:
        client.keys(session, keys=["ctrl+n"])
        wait_action(client, session, lambda action: action.get("type") == "new_session")
    finally:
        try:
            client.close(session)
        except Exception:
            pass


def oracle_swallow_cancel(client):
    session = client.open("streaming", env={"AUTOMATA_TUI_FAULT": "swallow-cancel"})
    try:
        client.keys(session, keys=["esc"])
        wait_action(client, session, lambda action: action.get("type") == "cancel")
    finally:
        try:
            client.close(session)
        except Exception:
            pass


def oracle_wrong_permission(client):
    session = client.open("permission", env={"AUTOMATA_TUI_FAULT": "wrong-permission"})
    try:
        client.keys(session, keys=["alt+a"])
        action = wait_action(
            client, session, lambda action: action.get("type") == "permission_answer"
        )
        assert action.get("decision") == "once", f"wrong decision {action}"
    finally:
        try:
            client.close(session)
        except Exception:
            pass


def oracle_no_cleanup(client):
    session = client.open("streaming", env={"AUTOMATA_TUI_FAULT": "no-cleanup"})
    try:
        client.keys(session, keys=["ctrl+c"])
        client.wait(session, exit=True, timeout_ms=3000)
        screen = client.screen(session)
        assert screen["screen"]["alternate_screen"] is False, (
            "alternate screen not restored on exit"
        )
    finally:
        try:
            client.close(session)
        except Exception:
            pass


def oracle_wide_continuation(client):
    session = client.open("empty", env={"AUTOMATA_TUI_FAULT": "wide-continuation"})
    try:
        # Seed the row with non-blank cells so replacing them with a wide glyph
        # makes the blank continuation cell a changed cell in the frame diff.
        client.fixture(
            session,
            "patch_state",
            patch={
                "status": "complete",
                "transcript": [
                    {
                        "type": "say",
                        "id": "wide",
                        "say_kind": "markdown",
                        "title": "",
                        "text": "XXXXXXXXXXXX",
                    }
                ],
            },
        )
        client.wait(session, text="XXXXXXXXXXXX", timeout_ms=1200)
        client.fixture(
            session,
            "patch_state",
            patch={
                "status": "complete",
                "transcript": [
                    {
                        "type": "say",
                        "id": "wide",
                        "say_kind": "markdown",
                        "title": "",
                        "text": "界界界 abc",
                    }
                ],
            },
        )
        client.wait(session, text="界界界 abc", timeout_ms=1200)
    finally:
        try:
            client.close(session)
        except Exception:
            pass


def oracle_wrong_tab(client):
    session = client.open("showcase", env={"AUTOMATA_TUI_FAULT": "wrong-tab"})
    try:
        client.keys(session, keys=["alt+2"])
        client.wait(session, text="Raw file", timeout_ms=1200)
    finally:
        try:
            client.close(session)
        except Exception:
            pass


def oracle_stale_resize(client):
    session = client.open("showcase", env={"AUTOMATA_TUI_FAULT": "stale-resize"})
    try:
        client.resize(session, 60, 16)
        client.wait(session, text="terminal too small", timeout_ms=1200)
    finally:
        try:
            client.close(session)
        except Exception:
            pass


def oracle_swallow_stop(client):
    session = client.open("showcase", env={"AUTOMATA_TUI_FAULT": "swallow-stop"})
    try:
        client.keys(session, keys=["alt+5"])
        client.wait(session, text="Find UTF-8 split edge cases")
        client.keys(session, keys=["s"])
        wait_action(
            client, session, lambda action: action.get("type") == "stop_subagent"
        )
    finally:
        try:
            client.close(session)
        except Exception:
            pass


def oracle_ignore_plugin_default(client):
    session = client.open(
        "showcase", env={"AUTOMATA_TUI_FAULT": "ignore-plugin-default"}
    )
    try:
        shot = client.screenshot(
            session, "ignore-default", directory=ARTIFACTS / "faults"
        )
        ansi = Path(shot["artifacts"]["ansi"]).read_text()
        assert "90;216;230" in ansi, "Pulse accent preset missing"
        assert "2;2;3" in ansi, "Pulse background preset missing"
    finally:
        try:
            client.close(session)
        except Exception:
            pass


CASES = [
    ("drop-key", oracle_drop_key, "first key event lost; draft assertion catches"),
    ("stale-frame", oracle_stale_frame, "frame not repainted after input"),
    ("skip-clear", oracle_skip_clear, "initial screen clear omitted"),
    ("newline-frame", oracle_newline_frame, "raw newline emitted in raw mode"),
    ("swallow-submit", oracle_swallow_submit, "Enter action swallowed"),
    ("wrong-action", oracle_wrong_action, "new session sent wrong action"),
    ("swallow-cancel", oracle_swallow_cancel, "Escape cancel swallowed"),
    ("wrong-permission", oracle_wrong_permission, "permission decision flipped"),
    ("no-cleanup", oracle_no_cleanup, "terminal/alternate-screen cleanup skipped"),
    (
        "wide-continuation",
        oracle_wide_continuation,
        "wide-glyph continuation cell emitted",
    ),
    ("wrong-tab", oracle_wrong_tab, "Alt-2 opens the wrong view"),
    ("stale-resize", oracle_stale_resize, "resize event ignored"),
    ("swallow-stop", oracle_swallow_stop, "subagent stop action swallowed"),
    (
        "ignore-plugin-default",
        oracle_ignore_plugin_default,
        "plugin default style ignored",
    ),
]


def main():
    caught = []
    survived = []
    for name, oracle, description in CASES:
        try:
            with TuiMcp() as client:
                oracle(client)
            survived.append({"fault": name, "description": description})
            print(f"SURVIVED - {name}: {description}")
        except Exception as error:  # noqa: BLE001
            message = str(error).splitlines()[0][:160]
            caught.append(
                {"fault": name, "description": description, "caught": message}
            )
            print(f"caught - {name}: {message}")
    report = {"caught": caught, "survived": survived, "total": len(CASES)}
    (ARTIFACTS / "faults.json").write_text(json.dumps(report, indent=2) + "\n")
    print()
    print(f"faults: {len(caught)}/{len(CASES)} injected defects caught")
    if survived:
        sys.exit(1)


if __name__ == "__main__":
    main()
