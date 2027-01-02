#!/usr/bin/env python3
"""Deterministic TUI interaction suite driven through the headless TUI MCP."""

import json
import os
import traceback
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))

from mcp_client import McpError, TuiMcp  # noqa: E402

ARTIFACTS = HERE / "artifacts" / "mcp"
ARTIFACTS.mkdir(parents=True, exist_ok=True)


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
TUI = TARGET / "debug" / "replen-tui"
DAEMON = TARGET / "debug" / "replend"
SANDBOX = TARGET / "debug" / "replen-sandbox-exec"
PYTHON_PATH = _resolve_python()

passed = 0
failures = []


def test(name):
    def decorator(fn):
        global passed
        wanted = os.environ.get("REPLEN_TUI_TEST_FILTER")
        if wanted and wanted.lower() not in name.lower():
            return fn
        previous_config = os.environ.get("XDG_CONFIG_HOME")
        previous_home = os.environ.get("REPLEN_HOME")
        config_root = Path(
            tempfile.mkdtemp(prefix="replen-mcp-config-", dir="/tmp/opencode")
        )
        os.environ["XDG_CONFIG_HOME"] = str(config_root)
        os.environ["REPLEN_HOME"] = str(config_root / "replen")
        try:
            try:
                fn()
                passed += 1
                print(f"ok {passed} - {name}")
            except Exception as error:  # noqa: BLE001
                failures.append((name, traceback.format_exc()))
                print(f"not ok - {name}: {error}")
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
        return fn

    return decorator


def assert_true(condition, message="assertion failed"):
    if not condition:
        raise AssertionError(message)


def assert_contains(text, needle, message=None):
    if needle not in text:
        raise AssertionError(message or f"expected {needle!r} in screen:\n{text}")


def assert_absent(text, needle, message=None):
    if needle in text:
        raise AssertionError(message or f"unexpected {needle!r} in screen:\n{text}")


def hide_tab_hover(client, session, card_marker):
    for _ in range(3):
        client.mouse(session, "move", 1, 30)
        try:
            client.wait(session, absent=card_marker, timeout_ms=600)
            return
        except McpError:
            continue
    raise AssertionError(f"hover card {card_marker!r} did not hide")


def token_position(text, token):
    for row, line in enumerate(text.splitlines()):
        col = line.find(token)
        if col >= 0:
            return col, row
    raise AssertionError(f"token {token!r} not found:\n{text}")


def modal_text(text, title):
    lines = text.splitlines()
    start = next(i for i, line in enumerate(lines) if f"┌ {title}" in line)
    left = lines[start].index("┌")
    right = lines[start].find("┐", left)
    right = right if right >= 0 else len(lines[start]) - 1
    out = []
    for line in lines[start:]:
        if "└" in line:
            break
        out.append(line[left : right + 1] if len(line) > left else "")
    return "\n".join(out)


def free_port():
    sock = socket.socket()
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
    sock.close()
    return port


def wait_until(predicate, timeout=4.0, label="condition"):
    deadline = time.time() + timeout
    while time.time() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(0.04)
    raise AssertionError(f"timeout waiting for {label}")


def wait_action(client, session, kind, timeout=4.0):
    def check():
        actions = client.actions(session)
        return actions[-1] if actions and actions[-1].get("type") == kind else None

    return wait_until(check, timeout, f"action {kind}")


def wait_screen_change(client, session, before, label, timeout=4.0):
    wait_until(
        lambda: client.screen(session)["text"] != before,
        timeout,
        label,
    )


def cleanup_session(client, session):
    try:
        client.close(session)
    except Exception:
        pass


@test("MCP protocol lists the TUI tool surface")
def _():
    with TuiMcp() as client:
        assert_true(client.server_info.get("name") == "replen", str(client.server_info))
        names = {tool["name"] for tool in client.list_tools()}
        expected = {
            "tui_open",
            "tui_close",
            "tui_list",
            "tui_keys",
            "tui_mouse",
            "tui_resize",
            "tui_signal",
            "tui_wait",
            "tui_screen",
            "tui_screenshot",
            "tui_state",
            "tui_fixture",
            "tui_trace",
            "tui_replay",
            "tui_diff",
            "tui_find",
            "tui_focus",
            "tui_clipboard",
            "tui_frames",
            "tui_io",
        }
        assert_true(expected <= names, f"missing tools: {sorted(expected - names)}")
        for tool in client.list_tools():
            assert_true(
                tool.get("inputSchema", {}).get("type") == "object",
                f"schema {tool['name']}",
            )


@test("PTY screen, ANSI/no-colour and PNG/SVG screenshot artifacts")
def _():
    with TuiMcp() as client:
        session = client.open("showcase", cols=120, rows=36)
        try:
            screen = client.screen(session)
            assert_contains(screen["text"], "replen /")
            assert_contains(screen["text"], "System")
            assert_contains(screen["text"], "Plugins")
            assert_absent(screen["text"], "Debug raw")
            state = client.state(session)
            assert_true(state["cols"] == 120 and state["rows"] == 36, str(state))
            assert_true(state["process"]["running"] is True, str(state))
            assert_true(state["alternate_screen"] is True, "alternate screen active")
            assert_true(state["raw_has_clear"] is True, "first frame clears")
            assert_true(
                state["raw_has_newline"] is False,
                "raw interactive frames have no newline",
            )
            shot = client.screenshot(session, "showcase-120x36")
            artifacts = shot["artifacts"]
            for key in ("text", "ansi", "json", "svg", "png"):
                path = Path(artifacts[key])
                assert_true(
                    path.is_file() and path.stat().st_size > 20,
                    f"{key} artifact missing",
                )
            assert_true(
                Path(artifacts["png"]).read_bytes().startswith(b"\x89PNG"), "PNG magic"
            )
            assert_true("<svg" in Path(artifacts["svg"]).read_text(), "SVG root")
            ansi = Path(artifacts["ansi"]).read_text()
            assert_true("\x1b[38;2;" in ansi, "colour screen has truecolour SGR")
            cells = client.screen(session, cells=True)["screen"]["cells"]
            assert_true(
                len(cells) == 36 and len(cells[0]) == 120, "cell grid dimensions"
            )
            # diff helper against the current snapshot equals no rows changed.
            diff = client.diff(session, screen["screen"])
            assert_true(diff["text_equal"] is True, str(diff))
            # NO_COLOR path.
            plain = client.open(
                "showcase", cols=120, rows=36, no_color=True, env={"NO_COLOR": "1"}
            )
            try:
                plain_shot = client.screenshot(plain, "showcase-no-color")
                plain_ansi = Path(plain_shot["artifacts"]["ansi"]).read_text()
                assert_true(
                    "\x1b[38;2;" not in plain_ansi,
                    "NO_COLOR frame has no truecolour SGR",
                )
                assert_contains(plain_shot["text"], "replen /")
            finally:
                client.close(plain)
        finally:
            cleanup_session(client, session)


@test(
    "launch modes: --once, --help, invalid keymap, --no-start and real daemon auto-start"
)
def _():
    with TuiMcp() as client:
        once = client.tool(
            "tui_open",
            {
                "fixture": "showcase",
                "cols": 100,
                "rows": 30,
                "args": ["--once", "--width", "100", "--height", "30"],
            },
        )
        once_id = once["session_id"]
        done = client.wait(once_id, exit=True, timeout_ms=4000)
        assert_contains(done["text"], "replen /")
        assert_contains(done["text"], "System")
        assert_absent(done["text"], "Debug raw")
        client.close(once_id)

        help_open = client.tool("tui_open", {"fixture": "showcase", "args": ["--help"]})
        help_id = help_open["session_id"]
        help_done = client.wait(help_id, exit=True, timeout_ms=3000)
        assert_contains(help_done["text"], "usage: replen-tui")
        client.close(help_id)

        bad_dir = Path(tempfile.mkdtemp(prefix="replen-mcp-badkey-"))
        bad_keymap = bad_dir / "bad.json"
        bad_keymap.write_text("{ not json")
        try:
            bad = client.tool(
                "tui_open", {"fixture": "showcase", "keymap": str(bad_keymap)}
            )
            bad_id = bad["session_id"]
            bad_exit = client.wait(bad_id, exit=True, timeout_ms=3000)
            assert_true(bad_exit["process"]["exit_code"] == 2, str(bad_exit["process"]))
            assert_true(
                bad_exit["screen"]["alternate_screen"] is False,
                "invalid keymap must fail before entering alternate screen/raw mode",
            )
            assert_contains(bad_exit["text"], "replen-tui:")
            client.close(bad_id)
        finally:
            shutil.rmtree(bad_dir, ignore_errors=True)

        no_start_state = Path(tempfile.mkdtemp(prefix="replen-mcp-nostart-state-"))
        no_start_ws = Path(tempfile.mkdtemp(prefix="replen-mcp-nostart-ws-"))
        try:
            ns = client.tool(
                "tui_open",
                {
                    "args": ["--no-start"],
                    "state_dir": str(no_start_state),
                    "workspace": str(no_start_ws),
                    "env": {"REPLEN_PORT": str(free_port())},
                },
            )
            ns_id = ns["session_id"]
            ns_exit = client.wait(ns_id, exit=True, timeout_ms=4000)
            assert_true(ns_exit["process"]["exit_code"] != 0, "no-start must fail")
            assert_contains(ns_exit["text"], "no replen daemon")
            client.close(ns_id)
        finally:
            shutil.rmtree(no_start_state, ignore_errors=True)
            shutil.rmtree(no_start_ws, ignore_errors=True)

        # Real daemon auto-start and clean close.
        state_dir = Path(tempfile.mkdtemp(prefix="replen-mcp-daemon-state-"))
        ws = Path(tempfile.mkdtemp(prefix="replen-mcp-daemon-ws-"))
        port = free_port()
        env = {
            "REPLEN_DAEMON": str(DAEMON),
            "REPLEN_PORT": str(port),
            "REPLEN_PYTHON_PATH": str(PYTHON_PATH),
            "REPLEN_SANDBOX_EXEC": str(SANDBOX),
        }
        try:
            opened = client.tool(
                "tui_open",
                {
                    "state_dir": str(state_dir),
                    "workspace": str(ws),
                    "env": env,
                    "cols": 120,
                    "rows": 36,
                },
            )
            sid = opened["session_id"]
            try:
                client.wait(sid, text="replen /", timeout_ms=10000)
                discovery = state_dir / "server.json"
                assert_true(discovery.is_file(), "daemon published server.json")
                info = json.loads(discovery.read_text())
                assert_true(info["url"] == f"http://127.0.0.1:{port}", str(info))
                health = json.loads(
                    urllib.request.urlopen(
                        info["url"] + "/api/health", timeout=3
                    ).read()
                )
                assert_true(
                    health.get("ok") is True and health.get("url") == info["url"],
                    str(health),
                )
                body = (
                    urllib.request.urlopen(info["url"] + "/", timeout=3).read().decode()
                )
                assert_true("<title>Replen</title>" in body, "daemon hosted web UI")
                client.screenshot(sid, "daemon-autostart-120x36")
                daemon_pid = info["pid"]
                # Real Go plugin control is projected through daemon snapshot into the TUI palette.
                client.keys(sid, keys=["ctrl+p"])
                client.wait(sid, text="Command palette")
                client.keys(sid, text="plugin style")
                client.wait(sid, text="Plugin style: Pulse")
                client.keys(sid, keys=["esc"])
                client.wait(sid, absent="Command palette")
            finally:
                client.close(sid)
            time.sleep(0.2)
            assert_true(
                not Path(f"/proc/{daemon_pid}").exists(),
                "auto-started daemon stopped on close",
            )
            assert_true(state_dir.exists(), "MCP preserved caller-supplied state dir")
            assert_true(ws.exists(), "MCP preserved caller-supplied workspace")
        finally:
            shutil.rmtree(state_dir, ignore_errors=True)
            shutil.rmtree(ws, ignore_errors=True)


@test("composer draft, editing, paste, submit, history, error banner and retention")
def _():
    with TuiMcp() as client:
        session = client.open("empty", env={"REPLEN_REDUCED_MOTION": "1"})
        try:
            client.keys(session, text="at?s tst")
            client.wait(session, text="at?s tst▏")
            client.keys(
                session, keys=["home", "backspace", "end", "left", "left", "delete"]
            )
            client.wait(session, text="at?s tt")
            client.keys(session, keys=["ctrl+u"])
            client.wait(session, text="Message the agent")
            client.keys(session, paste="line1\nline2")
            wrapped = client.wait(session, text="line2▏")
            assert_contains(wrapped["text"], "line1")
            ## Composer grows vertically for explicit newlines instead of
            ## truncating them into a single line.
            lines = wrapped["text"].splitlines()
            assert_true(
                any("line1" in line for line in lines)
                and any("line2▏" in line for line in lines),
                "multiline draft must render as multiple rows",
            )
            client.keys(session, keys=["enter"])
            wait_action(client, session, "submit")
            client.wait(session, text="Message the agent")
            actions = client.actions(session)
            assert_true(
                actions[-1]
                == {"type": "submit", "text": "line1\nline2", "mode": "next_round"},
                str(actions[-1]),
            )
            # History recall.
            client.keys(session, keys=["up"])
            client.wait(session, text="line2▏")
            client.keys(session, keys=["down"])
            client.wait(session, text="Message the agent")
            # Error banner and draft retention.
            client.fixture(session, "fault", action_error=True)
            client.keys(session, text="keep me")
            client.keys(session, keys=["enter"])
            failed = client.wait(
                session, text="fixture action failure (fixture_action_error)"
            )
            assert_contains(failed["text"], "keep me▏")
            client.keys(session, keys=["esc"])
            client.wait(session, absent="fixture action failure")
            client.fixture(session, "fault", action_error=False)
            client.screenshot(session, "composer-error-cleared")
        finally:
            cleanup_session(client, session)


@test(
    "overlays, palette fuzzy filter/actions, help/artifact/permission modals and modal Escape"
)
def _():
    with TuiMcp() as client:
        session = client.open("showcase")
        try:
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="srch")
            client.wait(session, text="› srch")
            time.sleep(0.1)
            filtered = client.screen(session)["text"]
            assert_contains(filtered, "Search transcript")
            modal = modal_text(filtered, "Command palette")
            assert_absent(modal, "New session")
            client.keys(session, keys=["enter"])
            client.wait(session, text="Search transcript")
            client.keys(session, keys=["esc"])
            client.wait(session, absent="Search transcript")

            client.keys(session, keys=["f1"])
            help_view = client.wait(session, text="Keyboard shortcuts")
            assert_contains(help_view["text"], "Ctrl+F   search transcript")
            assert_contains(help_view["text"], "Alt-A/D  approve / deny permission")
            client.keys(session, keys=["f1"])
            client.wait(session, absent="Keyboard shortcuts")

            client.keys(session, keys=["ctrl+o"])
            artifact = client.wait(session, text="Artifacts")
            assert_contains(artifact["text"], "parser.py")
            client.keys(session, keys=["esc"])
            client.wait(session, absent="Artifacts")

            client.keys(session, keys=["f1"])
            plugin_help = client.wait(session, text="Keyboard shortcuts")
            assert_contains(plugin_help["text"], "Alt-C    plugin controls")
            assert_contains(plugin_help["text"], "plugin: Alt-C plugin controls")
            client.keys(session, keys=["esc"])
            client.wait(session, absent="Keyboard shortcuts")

            client.keys(session, keys=["alt+p"])
            permission_modal = client.wait(session, text="┌ Permission")
            assert_contains(permission_modal["text"], "No pending permission requests.")
            assert_absent(permission_modal["text"], "Permission approved")
            assert_absent(permission_modal["text"], "[ Approve once ]")
            client.keys(session, keys=["esc"])
            client.wait(session, absent="┌ Permission")

            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="new")
            client.keys(session, keys=["enter"])
            wait_action(client, session, "new_session")
            client.screenshot(session, "palette-new-session")

            # Sidebar styles are retired: toggling never renders a sidebar.
            client.keys(session, keys=["ctrl+b"])
            time.sleep(0.15)
            assert_absent(client.screen(session)["text"], "Subagents (")
            assert_contains(client.screen(session)["text"], "System")

            empty = client.open("empty")
            try:
                client.keys(empty, keys=["ctrl+o"])
                client.wait(empty, text="No artifacts in this session.")
                client.keys(empty, keys=["esc"])
                client.wait(empty, absent="No artifacts in this session.")
            finally:
                client.close(empty)

            # Escape closes a modal without cancelling a running session.
            streaming = client.open("streaming")
            try:
                client.keys(streaming, keys=["ctrl+p"])
                client.wait(streaming, text="Command palette")
                client.keys(streaming, keys=["esc"])
                client.wait(streaming, absent="Command palette")
                time.sleep(0.2)
                assert_true(
                    all(
                        action.get("type") != "cancel"
                        for action in client.actions(streaming)
                    ),
                    "Esc in modal must not cancel run",
                )
            finally:
                client.close(streaming)
        finally:
            cleanup_session(client, session)


@test("hostile document cannot hide or spoof host permission controls")
def _():
    with TuiMcp() as client:
        session = client.open("permission")
        try:
            client.fixture(
                session,
                "patch_state",
                patch={
                    "ui_document": {
                        "schema_version": 1,
                        "root": {
                            "id": "permission.approval",
                            "kind": "modal",
                            "text": "Approve permission",
                        },
                    }
                },
            )
            pending = client.wait(session, text="[ Approve once ]")
            assert_contains(pending["text"], "Apply the parser patch")
            client.keys(session, keys=["alt+a"])
            client.wait(session, absent="Permission pending")
            assert_true(client.actions(session)[-1]["decision"] == "once")
        finally:
            client.close(session)


@test("permission decisions via shortcuts, inline buttons and modal buttons")
def _():
    with TuiMcp() as client:
        session = client.open("permission")
        try:
            pending = client.screen(session)["text"]
            assert_contains(pending, "Alt-A/D permission")
            client.keys(session, keys=["alt+a"])
            client.wait(session, absent="Permission pending")
            assert_true(client.actions(session)[-1]["decision"] == "once")
            assert_true("Permission approved" not in client.screen(session)["text"])
            client.screenshot(session, "permission-approved")
        finally:
            client.close(session)

        session = client.open("permission")
        try:
            client.keys(session, keys=["alt+d"])
            client.wait(session, absent="Permission pending")
            assert_true(client.actions(session)[-1]["decision"] == "deny")
            assert_true("Permission denied" not in client.screen(session)["text"])
        finally:
            client.close(session)

        session = client.open("permission")
        try:
            text = client.screen(session)["text"]
            col, row = token_position(text, "[ Deny ]")
            client.mouse(session, "click", col + 1, row + 1)
            client.wait(session, absent="Permission pending")
            assert_true(client.actions(session)[-1]["decision"] == "deny")
            assert_true("Permission denied" not in client.screen(session)["text"])
        finally:
            client.close(session)

        session = client.open("permission")
        try:
            client.keys(session, keys=["alt+p"])
            modal = client.wait(session, text="[ Approve once ]")
            col, row = token_position(modal["text"], "[ Approve once ]")
            client.mouse(session, "click", col + 3, row + 1)
            client.wait(session, absent="Permission pending")
            assert_true(client.actions(session)[-1]["decision"] == "once")
            assert_true("Permission approved" not in client.screen(session)["text"])
            client.screenshot(session, "permission-modal-approved")
        finally:
            client.close(session)


@test("tab strip, style cycle, session switching/rename/delete/new and mouse clicks")
def _():
    with TuiMcp() as client:
        session = client.open("showcase", env={"REPLEN_REDUCED_MOTION": "1"})
        try:
            client.resize(session, 99, 30)
            time.sleep(0.15)
            assert_contains(client.screen(session)["text"], "Conversation")
            assert_absent(client.screen(session)["text"], "Subagents (")
            client.resize(session, 120, 36)
            time.sleep(0.15)
            for _ in range(2):
                client.keys(session, keys=["alt+s"])
                wait_until(
                    lambda: (
                        next(
                            (
                                a.get("style")
                                for a in reversed(client.actions(session))
                                if a.get("type") == "set_style"
                            ),
                            None,
                        )
                        == "pulse"
                    ),
                    4,
                    "pulse style",
                )
                assert_absent(client.screen(session)["text"], "Subagents (")
            assert_contains(client.screen(session)["text"], "replen-workspace")

            client.keys(session, keys=["alt+j"])
            client.wait(session, text="Selected session: Review parser patch")
            assert_true(client.actions(session)[-1]["session"] == "sess_review")
            client.keys(session, keys=["alt+k"])
            client.wait(session, text="Selected session: Fix streamed parser")

            text = client.screen(session)["text"]
            lines = text.splitlines()
            row = next(
                i
                for i, line in enumerate(lines)
                if "Fix streamed parser" in line
                and "Review parser patch" in line
                and "Investigate flaky" in line
            )
            col = lines[row].index("Investigate flaky")
            for attempt in range(2):
                client.mouse(session, "click", col + 2, row + 1)
                try:
                    wait_until(
                        lambda: (
                            (client.actions(session) or [{}])[-1]
                            == {"type": "select_session", "session": "sess_flaky"}
                        ),
                        1.5,
                        "Investigate tab click action",
                    )
                    break
                except AssertionError:
                    if attempt:
                        raise
            hide_tab_hover(client, session, "id: sess_flaky")
            client.wait(session, text="Selected session: Investigate flaky test")
            assert_true(client.actions(session)[-1]["session"] == "sess_flaky")

            client.keys(session, keys=["alt+r"])
            client.wait(session, text="Rename session")
            client.keys(session, keys=["ctrl+u"])
            client.keys(session, text="Renamed session")
            client.keys(session, keys=["enter"])
            wait_action(client, session, "rename_session")
            client.wait(session, text="Renamed session")
            client.wait(session, absent="Rename session")
            client.screenshot(session, "session-renamed")

            client.keys(session, keys=["alt+x"])
            client.wait(session, text="Delete session")
            client.keys(session, keys=["enter"])
            wait_action(client, session, "delete_session")
            client.wait(session, absent="Renamed session")
            client.wait(session, absent="┌ Delete session")

            # Closing a tab never deletes its session; reopening from Sessions
            # reuses the tab or creates one for a closed session.
            before_close = client.fixture(session, "snapshot")["snapshot"]
            assert_true(
                len(before_close["open_sessions"]) >= 2,
                str(before_close.get("open_sessions")),
            )
            client.keys(session, keys=["alt+w"])
            closed = wait_action(client, session, "close_session_tab")
            assert_true(closed["type"] == "close_session_tab", str(closed))
            assert_true(
                client.actions(session)[-1].get("type") == "close_session_tab",
                str(client.actions(session)[-1]),
            )
            after_close = client.fixture(session, "snapshot")["snapshot"]
            assert_true(
                len(after_close["sessions"]) == len(before_close["sessions"]),
                "closing a tab must keep the living session",
            )
            assert_true(
                len(after_close["open_sessions"])
                == len(before_close["open_sessions"]) - 1,
                str(after_close.get("open_sessions")),
            )
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="reopen closed session tab")
            client.keys(session, keys=["enter"])
            reopened = wait_action(client, session, "select_session")
            assert_true(reopened["type"] == "select_session", str(reopened))
            before_ids = [item["id"] for item in before_close["open_sessions"]]
            closed_position = before_ids.index(closed["session"])
            assert_true(
                reopened.get("position") == closed_position,
                f"reopen position {reopened} != {closed_position}",
            )
            restored = client.fixture(session, "snapshot")["snapshot"]
            restored_ids = [item["id"] for item in restored["open_sessions"]]
            assert_true(
                restored_ids == before_ids,
                f"reopen must restore previous index: {restored_ids} vs {before_ids}",
            )

            before_new = client.screen(session)["text"]
            col, row = token_position(before_new, "+ new")
            client.mouse(session, "click", col + 1, row + 1)
            wait_action(client, session, "new_session")
            wait_screen_change(client, session, before_new, "new session frame")

            client.keys(session, text="mouse send")
            client.wait(session, text="mouse send▏")
            text = client.screen(session)["text"]
            col, row = token_position(text, "[ Send ]")
            client.mouse(session, "click", col + 2, row + 1)
            action = wait_until(
                lambda: next(
                    (
                        a
                        for a in client.actions(session)
                        if a.get("type") == "submit" and a.get("text") == "mouse send"
                    ),
                    None,
                ),
                4,
                "mouse submit action",
            )
            client.wait(session, text="Message the agent")
        finally:
            cleanup_session(client, session)


@test("transcript scrolling, block rendering, wide glyphs, themes and resize floor")
def _():
    with TuiMcp() as client:
        session = client.open("long")
        try:
            client.keys(session, keys=["pageup"])
            client.wait(session, text="↑8")
            client.keys(session, keys=["pageup"])
            client.wait(session, text="↑16")
            client.keys(session, keys=["pagedown"])
            client.wait(session, text="↑8")
            client.keys(session, keys=["end"])
            client.wait(session, absent="↑8")
            client.mouse(session, "wheel_up", 60, 20)
            client.wait(session, text="↑3")
            client.mouse(session, "wheel_down", 60, 20)
            client.wait(session, absent="↑3")
            # Repl and System scroll long content with the wheel.
            client.keys(session, keys=["alt+2"])
            client.wait(session, text="Raw file")
            client.mouse(session, "wheel_down", 60, 20)
            client.wait(session, regex=r"line [0-9]+/")
            client.mouse(session, "wheel_up", 60, 20, shift=True)
            client.wait(session, text="cell 1/")
            client.keys(session, keys=["alt+3"])
            client.wait(session, text="System prompts sent to the model")
            client.mouse(session, "wheel_down", 60, 20)
            time.sleep(0.1)
            client.keys(session, keys=["alt+1"])
            client.keys(session, keys=["home"])
            client.wait(session, regex="↑[0-9]+")
            client.keys(session, keys=["end"])
            client.screenshot(session, "transcript-long-scrolled-end")
        finally:
            client.close(session)

        session = client.open("showcase")
        try:
            client.keys(session, keys=["home"])
            top = client.wait(session, text="[diagram]")
            for needle in ["[diagram]", "score = 42", "REPL cell 0"]:
                assert_contains(top["text"], needle)
            client.keys(session, keys=["end"])
            bottom = client.wait(session, text="Fixed")
            for needle in ["Fixed", "All checks are green"]:
                assert_contains(bottom["text"], needle)
            assert_true("Permission approved" not in bottom["text"])
            client.resize(session, 40, 10)
            small = client.wait(session, text="terminal too small")
            assert_contains(small["text"], "60x16")
            client.resize(session, 120, 36)
            client.wait(session, text="System")
            client.keys(session, keys=["f1"])
            client.wait(session, text="Keyboard shortcuts")
            client.resize(session, 60, 16)
            client.wait(session, text="Keyboard shortcuts")
            client.screenshot(session, "modal-min-size-60x16")
            client.resize(session, 120, 36)
            client.wait(session, text="Fix streamed parser")
        finally:
            client.close(session)

        # Wide glyph rendering must not leak continuation cells into the diff.
        session = client.open("empty")
        try:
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
            client.wait(session, text="界界界 abc")
            client.screenshot(session, "wide-glyph")
        finally:
            client.close(session)

        # Explicit themes alter truecolour output on non-paired styles.
        session = client.open("showcase", style="pulse", theme="tokyo-night")
        try:
            shot = client.screenshot(session, "theme-tokyo-night")
            ansi = Path(shot["artifacts"]["ansi"]).read_text()
            assert_true("38;2;122;162;247" in ansi, "tokyo keyword colour")
            client.keys(session, keys=["alt+t"])
            picker = client.wait(session, text="Select theme (live preview)")
            assert_contains(picker["text"], "e edit copy")
            client.keys(session, keys=["down"])
            time.sleep(0.25)
            preview = client.screenshot(session, "theme-picker-preview")
            assert_true(
                Path(preview["artifacts"]["ansi"]).read_text() != ansi,
                "theme preview changes colours",
            )
            client.keys(session, keys=["enter"])
            time.sleep(0.25)
            shot2 = client.screenshot(session, "theme-picker-applied")
            assert_true(
                Path(shot2["artifacts"]["ansi"]).read_text() != ansi,
                "theme picker applies colours",
            )
        finally:
            client.close(session)


@test("transcript search: query, match count, navigation and clear")
def _():
    with TuiMcp() as client:
        session = client.open("showcase")
        try:
            client.keys(session, keys=["ctrl+f"])
            client.wait(session, text="Search transcript")
            client.keys(session, text="parser")
            client.keys(session, keys=["enter"])
            first = client.wait(session, regex=r"Search: parser\s+1/[0-9]+")
            assert_contains(first["text"], "› ")
            client.keys(session, keys=["alt+n"])
            time.sleep(0.2)
            second = client.screen(session)["text"]
            if "Search: parser" in second and "/" in second:
                assert_true(
                    second != first["text"],
                    "next match changes visible selection/scroll",
                )
            client.keys(session, keys=["esc"])
            client.wait(session, absent="Search: parser")

            client.keys(session, keys=["ctrl+f"])
            client.wait(session, text="Search transcript")
            client.keys(session, text="zzzz")
            client.keys(session, keys=["enter"])
            none = client.wait(session, text="No transcript matches")
            assert_contains(none["text"], "Search: zzzz")
            client.keys(session, keys=["esc"])
            client.wait(session, absent="Search:")
        finally:
            client.close(session)


@test("custom keymap rebindings bypass raw-mode before validation and preserve typing")
def _():
    directory = Path(tempfile.mkdtemp(prefix="replen-mcp-keymap-"))
    try:
        keymap = directory / "keymap.json"
        keymap.write_text(
            json.dumps(
                {
                    "palette": "f2",
                    "help": "f3",
                    "new_session": "f4",
                    "artifact": "f6",
                    "quit": "ctrl+q",
                    "cancel": "esc",
                    "submit": "enter",
                    "toggle_sidebar": "f7",
                    "style_cycle": "f8",
                }
            )
        )
        with TuiMcp() as client:
            session = client.open(
                "showcase",
                keymap=str(keymap),
                env={"REPLEN_REDUCED_MOTION": "1"},
            )
            try:
                client.keys(session, keys=["f2"])
                client.wait(session, text="Command palette")
                client.keys(session, keys=["esc"])
                client.wait(session, absent="Command palette")
                client.keys(session, keys=["f3"])
                client.wait(session, text="Keyboard shortcuts")
                client.keys(session, keys=["esc"])
                client.wait(session, absent="Keyboard shortcuts")
                before_new = client.screen(session)["text"]
                client.keys(session, keys=["f4"])
                wait_action(client, session, "new_session")
                wait_screen_change(
                    client, session, before_new, "custom keymap new session"
                )
                client.keys(session, text="a?t normal typing")
                client.wait(session, text="a?t normal typing▏")
                client.keys(session, keys=["ctrl+q"])
                done = client.wait(session, exit=True)
                assert_true(done["process"]["exit_code"] == 0, str(done["process"]))
            finally:
                cleanup_session(client, session)
    finally:
        shutil.rmtree(directory, ignore_errors=True)


@test("custom styles, custom theme colours, plugin control interface and validation")
def _():
    directory = Path(tempfile.mkdtemp(prefix="replen-mcp-custom-"))
    try:
        style_file = directory / "styles.json"
        theme_file = directory / "themes.json"
        style_file.write_text(
            json.dumps(
                {
                    "styles": [
                        {
                            "name": "file-compact",
                            "label": "File Compact",
                            "sidebar": False,
                            "sidebar_width": 20,
                            "sidebar_min_width": 100,
                            "footer_hints": False,
                        }
                    ]
                }
            )
        )
        theme_file.write_text(
            json.dumps(
                {
                    "name": "custom-night",
                    "label": "Custom Night",
                    "base": "ayu-dark",
                    "tokens": {"accent": "#ff00aa", "bg": "#101418"},
                    "syntax": {"keyword": "#ff00aa"},
                }
            )
        )
        with TuiMcp() as client:
            session = client.open(
                "showcase",
                style_file=str(style_file),
                theme_file=str(theme_file),
                style="file-compact",
                theme="custom-night",
            )
            try:
                text = client.screen(session)["text"]
                assert_absent(text, "Debug raw", "debug raw tab must be removed")
                assert_absent(
                    text, "F1 help", "custom footer_hints:false style hides hints"
                )
                shot = client.screenshot(session, "custom-style-theme")
                ansi = Path(shot["artifacts"]["ansi"]).read_text()
                assert_true("255;0;170" in ansi, "custom accent colour missing")
                assert_true("16;20;24" in ansi, "custom bg colour missing")
            finally:
                client.close(session)

            session = client.open("showcase")
            try:
                client.keys(session, keys=["alt+c"])
                modal = client.wait(session, text="Plugin controls")
                assert_contains(modal["text"], "plugin: Replen UI")
                assert_contains(modal["text"], "styles: pulse")
                assert_contains(modal["text"], "themes: ayu-dark")
                assert_contains(modal["text"], "signal")
                assert_contains(modal["text"], "dracula")
                assert_contains(modal["text"], "hint: Alt-1..9 switch tabs")
                client.keys(session, keys=["esc"])
                client.wait(session, absent="Plugin controls")

                default_text = client.screen(session)["text"]
                assert_contains(default_text, "System")
                assert_contains(default_text, "Plugins")
                default_shot = client.screenshot(session, "plugin-style-pulse")
                default_ansi = Path(default_shot["artifacts"]["ansi"]).read_text()
                assert_true("90;216;230" in default_ansi, "pulse accent missing")
                assert_true("2;2;3" in default_ansi, "pulse background missing")

                client.keys(session, keys=["ctrl+p"])
                client.wait(session, text="Command palette")
                client.keys(session, text="plugin style pulse")
                client.wait(session, text="Plugin style: Pulse")
                client.keys(session, keys=["enter"])
                wait_until(
                    lambda: next(
                        (
                            a
                            for a in client.actions(session)
                            if a.get("type") == "plugin_control"
                            and a.get("action", {}).get("style") == "pulse"
                        ),
                        None,
                    ),
                    4,
                    "plugin style apply",
                )
                client.wait(session, absent="Command palette")

                client.keys(session, keys=["ctrl+p"])
                client.wait(session, text="Command palette")
                client.keys(session, text="plugin theme dracula")
                client.wait(session, text="Plugin theme: Dracula")
                client.keys(session, keys=["enter"])
                wait_until(
                    lambda: next(
                        (
                            a
                            for a in client.actions(session)
                            if a.get("type") == "plugin_control"
                            and a.get("action", {}).get("theme") == "dracula"
                        ),
                        None,
                    ),
                    4,
                    "plugin theme apply",
                )
                time.sleep(0.25)
                shot = client.screenshot(session, "plugin-theme-dracula")
                ansi = Path(shot["artifacts"]["ansi"]).read_text()
                assert_true("189;147;249" in ansi, "plugin theme accent missing")
                assert_true("40;42;54" in ansi, "plugin theme background missing")
            finally:
                client.close(session)

            session = client.open("empty")
            try:
                client.fixture(
                    session,
                    "plugin_control",
                    control={
                        "version": 1,
                        "themes": [{"name": "bad", "tokens": {"nope": "#ffffff"}}],
                    },
                )
                rejected = client.wait(
                    session, text="plugin control rejected", timeout_ms=3000
                )
                assert_contains(rejected["text"], "unknown theme role 'nope'")
                client.keys(session, keys=["esc"])
                client.wait(session, absent="plugin control rejected")
            finally:
                client.close(session)

            conflict_file = directory / "conflict-style.json"
            conflict_file.write_text(
                json.dumps(
                    {
                        "styles": [
                            {
                                "name": "pulse",
                                "label": "User Pulse",
                                "sidebar": False,
                                "sidebar_width": 20,
                                "sidebar_min_width": 100,
                                "footer_hints": False,
                            }
                        ]
                    }
                )
            )
            session = client.open(
                "showcase", style_file=str(conflict_file), style="pulse"
            )
            try:
                conflict = client.wait(
                    session, text="plugin control rejected", timeout_ms=3000
                )
                assert_contains(
                    conflict["text"], "conflicts with a user style definition"
                )
                assert_absent(client.screen(session)["text"], "Debug raw")
            finally:
                client.close(session)

            bad_style = directory / "bad-style.json"
            bad_style.write_text(json.dumps({"styles": [{"name": "bad name"}]}))
            bad_theme = directory / "bad-theme.json"
            bad_theme.write_text(
                json.dumps({"name": "bad", "tokens": {"accent": "not-a-colour"}})
            )
            for label, params, expected in [
                ("style", {"style_file": str(bad_style)}, "style name"),
                ("theme", {"theme_file": str(bad_theme)}, "invalid colour"),
            ]:
                opened = client.tool("tui_open", {"fixture": "showcase", **params})
                sid = opened["session_id"]
                exit_view = client.wait(sid, exit=True, timeout_ms=3000)
                assert_true(
                    exit_view["process"]["exit_code"] == 2,
                    f"{label}: {exit_view['process']}",
                )
                assert_contains(exit_view["text"], expected)
                assert_true(
                    exit_view["screen"]["alternate_screen"] is False,
                    f"{label}: invalid file must fail before raw mode",
                )
                client.close(sid)
    finally:
        shutil.rmtree(directory, ignore_errors=True)


THEME_MATRIX = [
    ("signal", "90;216;230", "2;2;3"),
    ("dracula", "189;147;249", "40;42;54"),
    ("one-dark", "97;175;239", "40;44;52"),
    ("tokyo-night-storm", "122;162;247", "36;40;59"),
    ("github-light", "9;105;218", "255;255;255"),
    ("rose-pine-moon", "196;167;231", "35;33;54"),
]

VIEW_MATRIX = [
    (2, "repl", "Raw file", ["REPL cell 0", "Raw file"]),
    (
        3,
        "system",
        "System prompts sent to the model",
        ["System instructions", "REPL-Tools"],
    ),
    (
        4,
        "symbols",
        "Symbols from REPL cells",
        ["decode_chunk", "SIZE", "DATE (UTC)"],
    ),
    (
        5,
        "subagents",
        "Find UTF-8 split edge cases",
        ["Open trace", "Stop"],
    ),
    (
        6,
        "plugins",
        "Plugin activity, registered plugins",
        ["replen-tui-panel", "replen-ui"],
    ),
    (
        7,
        "mcp",
        "MCP servers available to this session",
        ["filesystem", "Local workspace file access server"],
    ),
]


@test("six tinty themes, Pulse-only default and seven-view screenshot matrix")
def _():
    styles_dir = ARTIFACTS / "styles"
    if styles_dir.exists():
        shutil.rmtree(styles_dir)
    styles_dir.mkdir(parents=True, exist_ok=True)
    with TuiMcp() as client:
        session = client.open("showcase", cols=144, rows=44)
        try:
            text = client.screen(session)["text"]
            for needle in [
                "Conversation",
                "Terminals 6",
                "System 7",
                "Symbols 6",
                "Subagents 2",
                "Plugins",
                "MCP",
                "Todolist 3",
            ]:
                assert_contains(text, needle)
            assert_absent(text, "Debug raw")
            assert_absent(text, "Context")
            assert_absent(text, "Subagents (")
            default_shot = client.screenshot(session, "default-pulse")
            default_ansi = Path(default_shot["artifacts"]["ansi"]).read_text()
            assert_true("90;216;230" in default_ansi, "default Pulse accent missing")
            assert_true("2;2;3" in default_ansi, "default Pulse background missing")
            # Default is Pulse only; retired layouts fall back to Pulse.
            for retired in ("ember-atelier", "nocturne", "paper-editorial"):
                assert_absent(text, retired)
        finally:
            client.close(session)

        for theme, accent, background in THEME_MATRIX:
            session = client.open(
                "showcase",
                cols=160,
                rows=44,
                style="pulse",
                theme=theme,
                wait_text="replen /",
            )
            try:
                text = client.screen(session)["text"]
                assert_contains(text, "replen /")
                assert_absent(text, "Subagents (")

                client.keys(session, keys=["home"])
                marker = "You"
                top = client.wait(session, text=marker)
                assert_contains(top["text"], "Message the agent")
                shot = client.screenshot(
                    session, f"style-{theme}-conversation", directory=styles_dir
                )
                ansi = Path(shot["artifacts"]["ansi"]).read_text()
                assert_true(accent in ansi, f"{theme}: accent {accent} missing")
                assert_true(
                    background in ansi, f"{theme}: background {background} missing"
                )
                png = Path(shot["artifacts"]["png"])
                assert_true(
                    png.read_bytes().startswith(b"\x89PNG"),
                    f"{theme}: PNG artifact missing",
                )

                for number, name, needle, extras in VIEW_MATRIX:
                    client.keys(session, keys=[f"alt+{number}"])
                    view = client.wait(session, text=needle)
                    for extra in extras:
                        assert_contains(
                            view["text"], extra, f"{theme}/{name}: missing {extra}"
                        )
                    if name == "system":
                        for hidden in (
                            "User context",
                            "Agent context",
                            "Context parts",
                        ):
                            assert_absent(
                                view["text"],
                                hidden,
                                f"{theme}/system leaked {hidden}",
                            )
                    client.screenshot(
                        session, f"style-{theme}-{name}", directory=styles_dir
                    )
            finally:
                client.close(session)

        # NO_COLOR path keeps layout and drops truecolour escapes.
        session = client.open(
            "showcase",
            cols=144,
            rows=44,
            style="pulse",
            theme="paper-editorial",
            no_color=True,
        )
        try:
            client.wait(session, text="replen /")
            shot = client.screenshot(
                session, "no-color-paper-editorial", directory=styles_dir
            )
            ansi = Path(shot["artifacts"]["ansi"]).read_text()
            assert_absent(ansi, "38;2;", "NO_COLOR must suppress foreground truecolour")
            assert_absent(ansi, "48;2;", "NO_COLOR must suppress background truecolour")
            assert_contains(shot["text"], "Conversation")
            assert_contains(shot["text"], "Fix streamed parser")
        finally:
            client.close(session)

        # Colour profiles downgrade truecolour output without changing layout.
        session = client.open(
            "showcase", cols=120, rows=36, env={"REPLEN_COLOR_PROFILE": "256"}
        )
        try:
            shot = client.screenshot(session, "profile-256", directory=styles_dir)
            ansi = Path(shot["artifacts"]["ansi"]).read_text()
            assert_true("38;5;" in ansi, "256 profile must emit indexed foreground")
            assert_absent(
                ansi, "38;2;", "256 profile must not emit truecolour foreground"
            )
            assert_absent(
                ansi, "48;2;", "256 profile must not emit truecolour background"
            )
        finally:
            client.close(session)
        session = client.open(
            "showcase", cols=120, rows=36, env={"REPLEN_COLOR_PROFILE": "16"}
        )
        try:
            shot = client.screenshot(session, "profile-16", directory=styles_dir)
            ansi = Path(shot["artifacts"]["ansi"]).read_text()
            assert_absent(
                ansi, "38;2;", "16 profile must not emit truecolour foreground"
            )
            assert_absent(
                ansi, "38;5;", "16 profile must not emit 256-colour foreground"
            )
            assert_true(
                "\x1b[3" in ansi or "\x1b[9" in ansi, "16 profile must emit SGR colours"
            )
        finally:
            client.close(session)
        session = client.open("showcase", cols=120, rows=36, no_color=True)
        try:
            shot = client.screenshot(session, "profile-mono", directory=styles_dir)
            ansi = Path(shot["artifacts"]["ansi"]).read_text()
            assert_absent(ansi, "38;", "mono profile must not emit foreground colours")
            assert_absent(ansi, "48;", "mono profile must not emit background colours")
            assert_true(
                "\x1b[7m" in ansi, "mono profile must keep reverse selection cue"
            )
        finally:
            client.close(session)

        # Narrow terminals keep navigation usable without a sidebar.
        for theme, _accent, _background in THEME_MATRIX:
            session = client.open(
                "showcase",
                cols=80,
                rows=24,
                style="pulse",
                theme=theme,
                wait_text="replen /",
            )
            try:
                narrow = client.screen(session)["text"]
                assert_absent(narrow, "terminal too small")
                assert_contains(narrow, "Conversation")
                assert_absent(narrow, "Subagents (")
                client.screenshot(
                    session, f"narrow-{theme}-80x24", directory=styles_dir
                )
            finally:
                client.close(session)

        matrix = sorted(path.name for path in styles_dir.glob("style-*.png"))
        assert_true(
            len(matrix) == 6 * 7,
            f"expected 6 themes x 7 views screenshots, got {len(matrix)}",
        )


@test(
    "tabbed views: counts, keyboard/mouse/palette navigation, list interactions and empty states"
)
def _():
    with TuiMcp() as client:
        session = client.open(
            "showcase", cols=144, rows=44, env={"REPLEN_REDUCED_MOTION": "1"}
        )
        try:
            text = client.screen(session)["text"]
            for needle in [
                "Terminals 6",
                "System 7",
                "Symbols 6",
                "Subagents 2",
                "Plugins 1",
                "MCP 1",
                "Todolist 3",
                "REPL-Tools 2",
            ]:
                assert_contains(text, needle)
            for retired in ("Context", "Debug raw"):
                assert_absent(text, retired)

            # Terminals: selection, raw toggle, rerun action, no system instructions.
            client.keys(session, keys=["alt+2"])
            terminals = client.wait(session, text="Raw file")
            assert_absent(terminals["text"], "LLM-created terminals")
            assert_absent(terminals["text"], "select one to inspect")
            client.keys(session, keys=["enter"])
            raw = client.wait(session, text="Rendered")
            assert_contains(raw["text"], "raw JSON")
            client.keys(session, keys=["enter"])
            client.wait(session, text="Raw file")
            client.wait(session, text="REPL cell 0")
            client.keys(session, keys=["r"])
            rerun = wait_until(
                lambda: next(
                    (a for a in client.actions(session) if a.get("type") == "rerun"),
                    None,
                ),
                4,
                "rerun action",
            )
            assert_true(rerun.get("cell") == 0, f"rerun action: {rerun}")
            client.screenshot(session, "tab-repl")

            # System: system prompts only; user context and prompt answers excluded.
            client.keys(session, keys=["ctrl+tab"])
            system = client.wait(session, text="System prompts sent to the model")
            for label in [
                "System instructions",
                "Tool surface",
                "REPL-Tools",
                "AGENTS.md",
                "REPL instructions",
                "Tool policy",
                "Plugin controls",
                "Session memory",
            ]:
                assert_contains(system["text"], label)
            for hidden in ("User context", "Agent context", "Context parts"):
                assert_absent(system["text"], hidden)
            lines = system["text"].splitlines()
            row = next(i for i, line in enumerate(lines) if "AGENTS.md" in line)
            col = lines[row].index("AGENTS.md")
            client.mouse(session, "click", col + 1, row + 1)
            folded = client.wait(session, text="precedence 1")
            assert_contains(folded["text"], "source: /home/operator/.../AGENTS.md")
            assert_contains(folded["text"], "1,840 tok est.")
            client.screenshot(session, "tab-system")

            # Symbols: inspect the held value with Enter/v and collapse with ^;
            # Annotate is retired.
            client.keys(session, keys=["alt+4"])
            client.wait(session, text="Symbols from REPL cells")
            symbols = client.screen(session)["text"]
            assert_contains(symbols, "main 4")
            assert_contains(symbols, "worker 2")
            assert_absent(symbols, "Annotate")
            client.keys(session, keys=["down"])
            client.keys(session, keys=["enter"])
            expanded = client.wait(session, text="class StreamDecoder:")
            assert_contains(expanded["text"], "value:")
            assert_contains(expanded["text"], "False")
            client.screenshot(session, "tab-symbols")
            client.keys(session, keys=["^"])
            client.wait(session, absent="value:")
            client.keys(session, keys=["v"])
            client.wait(session, text="value:")
            client.keys(session, keys=["^"])
            client.wait(session, absent="value:")
            client.keys(session, keys=["right"])
            client.wait(session, text="terminal 2/2")
            assert_contains(client.screen(session)["text"], "split_utf8")

            # Subagents: trace toggle and stop action, no Delegate action.
            client.keys(session, keys=["alt+5"])
            client.wait(session, text="Find UTF-8 split edge cases")
            assert_absent(client.screen(session)["text"], "Delegate via ai.agents")
            client.keys(session, keys=["enter"])
            trace = client.wait(session, text="trace:")
            assert_contains(trace["text"], "read crates/replen-events/src/decode.rs")
            client.screenshot(session, "tab-subagent-trace")
            client.keys(session, keys=["s"])
            stopped = wait_until(
                lambda: next(
                    (
                        a
                        for a in client.actions(session)
                        if a.get("type") == "stop_subagent"
                    ),
                    None,
                ),
                4,
                "stop_subagent action",
            )
            assert_true(stopped.get("id") == "sess_child_1", f"stop action: {stopped}")
            client.wait(session, text="stopped")

            # Plugin-contributed tabs: Plugins, MCP, Todolist and REPL-Tools.
            client.keys(session, keys=["alt+6"])
            plugins = client.wait(session, text="Plugin activity, registered plugins")
            assert_contains(plugins["text"], "replen-tui-panel")
            assert_contains(plugins["text"], "replen-ui")
            client.keys(session, keys=["alt+7"])
            mcp = client.wait(session, text="MCP servers available to this session")
            assert_contains(mcp["text"], "filesystem")
            assert_contains(mcp["text"], "Local workspace file access server")
            client.keys(session, keys=["alt+8"])
            todo = client.wait(session, text="Session panel from plugin replen-todo")
            assert_contains(todo["text"], "t1 Inspect parser boundary")
            assert_contains(todo["text"], "t2 Patch decoder")
            client.screenshot(session, "tab-todolist")
            client.keys(session, keys=["alt+9"])
            repl_tools = client.wait(session, text="REPL-Tool packages active")
            assert_contains(repl_tools["text"], "git")
            assert_contains(repl_tools["text"], "todo")

            # Palette tab navigation.
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="go to tab terminals")
            client.wait(session, text="Go to tab: Terminals")
            client.keys(session, keys=["enter"])
            client.wait(session, text="Raw file")
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="next tab")
            client.wait(session, text="Next tab")
            client.keys(session, keys=["enter"])
            client.wait(session, text="System prompts sent to the model")

            # Mouse clicks on top tabs.
            text = client.screen(session)["text"]
            col, row = token_position(text, "Symbols")
            client.mouse(session, "click", col + 1, row + 1)
            client.wait(session, text="Symbols from REPL cells")
            after_symbols = client.screen(session)["text"]
            col, row = token_position(after_symbols, "MCP")
            client.mouse(session, "click", col + 1, row + 1)
            client.wait(session, text="MCP servers available to this session")
            client.keys(session, keys=["alt+1"])
            client.wait(session, text="Message the agent")
        finally:
            client.close(session)

        # Empty states for every data view; Todolist is hidden when empty.
        empty = client.open(
            "empty", cols=144, rows=44, env={"REPLEN_REDUCED_MOTION": "1"}
        )
        try:
            for number, needle in [
                (2, "No REPL cells yet"),
                (3, "No system prompts captured yet"),
                (4, "No symbols in terminal main yet"),
                (5, "No subagents in this session"),
                (7, "No MCP servers configured"),
            ]:
                client.keys(empty, keys=[f"alt+{number}"])
                client.wait(empty, text=needle)
            empty_text = client.screen(empty)["text"]
            assert_absent(empty_text, "Todolist")
            assert_absent(empty_text, "Debug raw")
            client.keys(empty, keys=["alt+1"])
            client.wait(empty, text="Message the agent")
            client.keys(empty, text="still typing")
            client.wait(empty, text="still typing▏")
        finally:
            client.close(empty)


@test("built-in presets remain available without plugin control and apply locally")
def _():
    with TuiMcp() as client:
        session = client.open("empty", cols=144, rows=40)
        try:
            client.keys(session, keys=["alt+c"])
            modal = client.wait(session, text="Plugin controls")
            assert_absent(modal["text"], "No plugin controls available.")
            assert_contains(modal["text"], "styles: pulse")
            assert_contains(modal["text"], "themes: ayu-dark")
            assert_contains(modal["text"], "signal")
            assert_contains(modal["text"], "dracula")
            assert_contains(modal["text"], "hint: Alt-1..9 switch tabs")
            client.keys(session, keys=["esc"])
            client.wait(session, absent="Plugin controls")

            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="plugin style pulse")
            client.wait(session, text="Plugin style: Pulse")
            client.keys(session, keys=["enter"])
            applied = client.wait(session, text="Fixture session")
            assert_absent(applied["text"], "plugin_control_failed")
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="plugin theme dracula")
            client.wait(session, text="Plugin theme: Dracula")
            client.keys(session, keys=["enter"])
            time.sleep(0.25)
            shot = client.screenshot(session, "no-plugin-dracula")
            ansi = Path(shot["artifacts"]["ansi"]).read_text()
            assert_true("189;147;249" in ansi, "built-in dracula accent missing")
            assert_true("40;42;54" in ansi, "built-in dracula background missing")
        finally:
            client.close(session)


@test(
    "user skins: --print-skin roundtrip, workspace discovery, base16 import and live reload"
)
def _():
    directory = Path(tempfile.mkdtemp(prefix="replen-mcp-skins-"))
    try:
        workspace = directory / "workspace"
        state_dir = directory / "state"
        skins = workspace / ".replen" / "skins"
        skins.mkdir(parents=True)
        state_dir.mkdir()
        base = subprocess.check_output([str(TUI), "--print-skin", "pulse"], text=True)
        assert_contains(base, "schema = 1")
        assert_contains(base, 'header = "bar"')
        skin = (
            base.replace('name = "pulse"', 'name = "user-skin"')
            .replace('name = "signal"', 'name = "user-skin"')
            .replace("#5ad8e6", "#ff00aa")
        )
        skin_path = skins / "user-skin.toml"
        skin_path.write_text(skin)
        yaml = """system: "base16"
name: "Gruvbox test"
variant: "dark"
palette:
  base00: "#282828"
  base01: "#3c3836"
  base02: "#504945"
  base03: "#928374"
  base04: "#bdae93"
  base05: "#ebdbb2"
  base06: "#ebdbb2"
  base07: "#fbf1c7"
  base08: "#fb4934"
  base09: "#fe8019"
  base0A: "#fabd2f"
  base0B: "#b8bb26"
  base0C: "#8ec07c"
  base0D: "#83a598"
  base0E: "#d3869b"
  base0F: "#d65d0e"
"""
        (skins / "gruvbox.yaml").write_text(yaml)
        with TuiMcp() as client:
            session = client.open(
                "empty",
                cols=120,
                rows=32,
                workspace=str(workspace),
                state_dir=str(state_dir),
                style="user-skin",
                theme="user-skin",
                wait_text="replen",
            )
            try:
                shot = client.screenshot(session, "user-skin", directory=directory)
                ansi = Path(shot["artifacts"]["ansi"]).read_text()
                assert_true("255;0;170" in ansi, "user skin accent missing")
                assert_contains(shot["text"], "replen")
                # Live reload: edit the user skin and press r in the controls modal.
                skin_path.write_text(skin.replace("#ff00aa", "#00ffaa"))
                client.keys(session, keys=["alt+c"])
                modal = client.wait(session, text="Plugin controls")
                assert_contains(modal["text"], "r reload user skins from disk")
                client.keys(session, text="r")
                time.sleep(0.4)
                client.keys(session, keys=["esc"])
                client.wait(session, absent="Plugin controls")
                shot = client.screenshot(
                    session, "user-skin-reloaded", directory=directory
                )
                ansi = Path(shot["artifacts"]["ansi"]).read_text()
                assert_true(
                    "0;255;170" in ansi,
                    "user skin reload did not apply the edited accent",
                )
            finally:
                client.close(session)
            session = client.open(
                "empty",
                cols=120,
                rows=32,
                workspace=str(workspace),
                state_dir=str(state_dir),
                style="base16-gruvbox",
                theme="base16-gruvbox",
                wait_text="replen",
            )
            try:
                shot = client.screenshot(session, "base16-yaml", directory=directory)
                ansi = Path(shot["artifacts"]["ansi"]).read_text()
                assert_true("40;40;40" in ansi, "base16 yaml background missing")
                assert_true("131;165;152" in ansi, "base16 yaml accent missing")
            finally:
                client.close(session)
    finally:
        shutil.rmtree(directory, ignore_errors=True)


@test(
    "composer pickers: clickable chips, shortcuts, model filter, theme editor and credential flow"
)
def _():
    directory = Path(tempfile.mkdtemp(prefix="replen-mcp-pickers-"))
    try:
        workspace = directory / "workspace"
        state_dir = directory / "state"
        workspace.mkdir()
        state_dir.mkdir()
        env = {
            "XDG_CONFIG_HOME": str(directory / "config"),
            "HOME": str(directory / "home"),
        }
        with TuiMcp(env=env) as client:
            session = client.open(
                "showcase",
                cols=140,
                rows=36,
                workspace=str(workspace),
                state_dir=str(state_dir),
            )
            try:
                text = client.screen(session)["text"]
                lines = text.splitlines()
                model_row = next(
                    i
                    for i, line in enumerate(lines)
                    if "deepseek-v4.1-flash-1214 ▾" in line and "effort" in line
                )
                model_col = lines[model_row].index("deepseek-v4.1-flash-1214 ▾")
                # Composer model chip opens the picker; clicking a row selects it.
                client.mouse(session, "click", model_col + 10, model_row + 1)
                picker = client.wait(session, text="Select model")
                assert_contains(picker["text"], "type to filter")
                client.keys(session, text="glm")
                client.wait(session, text="GLM 5.3 Refuseless")
                client.keys(session, keys=["enter"])
                wait_action(client, session, "set_model")
                client.wait(session, text="glm-5.3-abliterated ▾")

                # Effort picker via Ctrl-T and agent cycle via Shift-Tab.
                client.keys(session, keys=["ctrl+t"])
                client.wait(session, text="Select effort level")
                client.keys(session, keys=["down"])
                client.keys(session, keys=["enter"])
                wait_action(client, session, "set_effort")
                client.keys(session, keys=["shift+tab"])
                action = wait_action(client, session, "set_agent")
                assert_true(action.get("agent") == "plan", str(action))
                client.wait(session, text="plan ▾")

                # Model cycle (F2) and model picker shortcut (Alt-M).
                previous_model = "glm-5.3-abliterated"
                client.keys(session, keys=["f2"])
                wait_until(
                    lambda: (
                        (client.actions(session) or [{}])[-1].get("type") == "set_model"
                        and (client.actions(session) or [{}])[-1].get("model")
                        != previous_model
                    ),
                    4,
                    "F2 model cycle",
                )
                client.keys(session, keys=["alt+m"])
                client.wait(session, text="Select model")
                client.keys(session, keys=["esc"])
                client.wait(session, absent="Select model")

                # Hover changes the chip styling without a click. Move away
                # first: a stationary pointer over the chip already hovers it
                # when the picker closes.
                client.mouse(session, "move", 2, 2)
                time.sleep(0.15)
                before = Path(
                    client.screenshot(session, "hover-before", directory=directory)[
                        "artifacts"
                    ]["ansi"]
                ).read_text()
                lines = client.screen(session)["text"].splitlines()
                chip_row = next(
                    i
                    for i, line in enumerate(lines)
                    if "effort" in line and "▾" in line
                )
                chip_col = max(0, lines[chip_row].index("▾") - 3)
                client.mouse(session, "move", chip_col + 1, chip_row + 1)
                time.sleep(0.2)
                after = Path(
                    client.screenshot(session, "hover-after", directory=directory)[
                        "artifacts"
                    ]["ansi"]
                ).read_text()
                assert_true(before != after, "hover should repaint the chip")

                # Independent theme picker + in-TUI editor saved to user themes.
                client.keys(session, keys=["alt+t"])
                client.wait(session, text="Select theme (live preview)")
                client.keys(session, text="e")
                editor = client.wait(session, text="Theme editor")
                assert_contains(editor["text"], "editing copy of")
                client.keys(session, keys=["enter"])
                for _ in range(12):
                    client.keys(session, keys=["backspace"])
                client.keys(session, text="#112233")
                client.keys(session, keys=["enter"])
                time.sleep(0.2)
                client.keys(session, text="s")
                client.wait(session, absent="Theme editor")
                skins_dir = directory / "config" / "replen" / "skins"
                wait_until(
                    lambda: any(skins_dir.glob("*-custom.toml")),
                    4,
                    "user theme file saved",
                )
                saved = next(skins_dir.glob("*-custom.toml"))
                assert_contains(saved.read_text(), "#112233")
                client.keys(session, keys=["alt+t"])
                customized = client.wait(session, text="Select theme (live preview)")
                assert_contains(customized["text"], saved.stem)
                client.keys(session, keys=["esc"])
                client.wait(session, absent="Select theme (live preview)")

                # Connect-provider flow masks the key and sends it only to the backend.
                client.keys(session, keys=["ctrl+p"])
                client.wait(session, text="Command palette")
                client.keys(session, text="credential")
                client.keys(session, keys=["enter"])
                client.wait(session, text="Connect provider")
                client.keys(session, text="refuseless")
                client.keys(session, keys=["enter"])
                client.wait(session, text="API key (masked")
                client.keys(session, text="placeholder-key")
                client.wait(session, text="••••")
                masked = client.screen(session)["text"]
                assert_absent(masked, "placeholder-key")
                assert_contains(masked, "••••")
                client.keys(session, keys=["enter"])
                action = wait_action(client, session, "credential_set")
                assert_true(
                    action.get("value") == "***", "fixture redacts credential value"
                )
                assert_absent(str(client.actions(session)), "placeholder-key")
            finally:
                client.close(session)
    finally:
        shutil.rmtree(directory, ignore_errors=True)


@test("automation management palette runs toggles pauses and approves")
def _():
    with TuiMcp() as client:
        session = client.open("showcase", cols=140, rows=36)
        try:
            client.fixture(
                session,
                "patch_state",
                patch={
                    "automations": {
                        "schema_version": 1,
                        "paused": False,
                        "automations": [
                            {
                                "id": "daily",
                                "name": "Daily review",
                                "enabled": True,
                                "next_run_ms": 123,
                                "last_run": {"status": "succeeded"},
                                "pending_approvals": 0,
                            }
                        ],
                        "pending_approvals": [{"id": "approval@manual@1"}],
                        "runs": [],
                    }
                },
            )
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="Automation: run Daily review")
            client.wait(session, text="Automation: run Daily review")
            client.keys(session, keys=["enter"])
            action = wait_action(client, session, "automation_run_now")
            assert_true(action.get("id") == "daily", str(action))
            client.wait(session, text="Automation daily run requested")
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="Automation: pause scheduler")
            client.wait(session, text="Automation: pause scheduler")
            client.keys(session, keys=["enter"])
            wait_action(client, session, "automation_pause")
            client.wait(session, text="Automation scheduler paused")
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="Automation: approve approval@manual@1")
            client.wait(session, text="Automation: approve approval@manual@1")
            client.keys(session, keys=["enter"])
            action = wait_action(client, session, "automation_approve")
            assert_true(action.get("occurrence") == "approval@manual@1", str(action))
        finally:
            client.close(session)


@test("plugin commands run from slash, palette and keybinding with validated effects")
def _():
    with TuiMcp() as client:
        session = client.open("showcase", cols=140, rows=36)
        try:
            client.keys(session, text="/status")
            client.keys(session, keys=["enter"])
            action = wait_action(client, session, "plugin_command")
            assert_true(action.get("id") == "replen-ui.status", str(action))
            client.wait(session, text="replen-ui command active")
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="Plugin command")
            client.wait(session, text="Plugin command: Show replen-ui status")
            client.keys(session, keys=["enter"])
            wait_until(
                lambda: (
                    len(
                        [
                            a
                            for a in client.actions(session)
                            if a.get("type") == "plugin_command"
                        ]
                    )
                    >= 2
                ),
                4,
                "palette plugin command",
            )
            client.keys(session, keys=["alt+y"])
            wait_until(
                lambda: (
                    len(
                        [
                            a
                            for a in client.actions(session)
                            if a.get("type") == "plugin_command"
                        ]
                    )
                    >= 3
                ),
                4,
                "keybinding plugin command",
            )
        finally:
            client.close(session)


@test("plugin keybindings, user overrides and reduced motion")
def _():
    with TuiMcp() as client:
        session = client.open(
            "showcase",
            cols=140,
            rows=36,
            style="pulse",
            theme="signal",
        )
        try:
            before = Path(
                client.screenshot(session, "plugin-before", directory=ARTIFACTS)[
                    "artifacts"
                ]["ansi"]
            ).read_text()
            client.keys(session, keys=["alt+g"])
            action = wait_action(client, session, "plugin_action")
            assert_true(action.get("id") == "replen-ui.cycle-theme", str(action))
            time.sleep(0.2)
            after = Path(
                client.screenshot(session, "plugin-after", directory=ARTIFACTS)[
                    "artifacts"
                ]["ansi"]
            ).read_text()
            assert_true(before != after, "plugin keybinding apply_theme repaints frame")
            client.keys(session, keys=["alt+v"])
            client.wait(session, text="replen-ui plugin active")
            client.keys(session, keys=["alt+b"])
            modal = client.wait(session, text="Plugin controls")
            assert_contains(modal["text"], "alt+g")
            client.keys(session, keys=["esc"])
            client.wait(session, absent="Plugin controls")
            # Palette exposes plugin commands.
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="cycle plugin theme")
            client.wait(session, text="Plugin: Cycle plugin theme")
            client.keys(session, keys=["enter"])
            wait_until(
                lambda: (
                    len(
                        [
                            a
                            for a in client.actions(session)
                            if a.get("type") == "plugin_action"
                        ]
                    )
                    >= 2
                ),
                4,
                "palette plugin action",
            )
        finally:
            client.close(session)
        directory = Path(tempfile.mkdtemp(prefix="replen-mcp-plugin-override-"))
        try:
            keymap = directory / "keymap.json"
            keymap.write_text(
                json.dumps({"plugin_bindings": {"replen-ui.cycle-theme": "alt+z"}})
            )
            session = client.open("showcase", cols=120, rows=36, keymap=str(keymap))
            try:
                client.keys(session, keys=["alt+g"])
                time.sleep(0.25)
                assert_true(
                    not client.actions(session),
                    "overridden plugin default key is disabled",
                )
                client.keys(session, keys=["alt+z"])
                action = wait_action(client, session, "plugin_action")
                assert_true(action.get("id") == "replen-ui.cycle-theme", str(action))
            finally:
                client.close(session)
        finally:
            shutil.rmtree(directory, ignore_errors=True)
    with TuiMcp() as client:
        session = client.open(
            "showcase", cols=120, rows=36, env={"REPLEN_REDUCED_MOTION": "1"}
        )
        try:
            client.keys(session, text="blink check")
            time.sleep(0.25)
            a = Path(
                client.screenshot(session, "reduced-motion-a", directory=ARTIFACTS)[
                    "artifacts"
                ]["ansi"]
            ).read_text()
            time.sleep(0.6)
            b = Path(
                client.screenshot(session, "reduced-motion-b", directory=ARTIFACTS)[
                    "artifacts"
                ]["ansi"]
            ).read_text()
            assert_true(a == b, "reduced motion keeps a steady caret")
        finally:
            client.close(session)


@test("MCP close preserves caller-supplied workspace and state_dir")
def _():
    directory = Path(tempfile.mkdtemp(prefix="replen-mcp-owned-"))
    try:
        workspace = directory / "workspace"
        state_dir = directory / "state"
        workspace.mkdir()
        state_dir.mkdir()
        (workspace / "keep.txt").write_text("keep workspace")
        (state_dir / "keep.txt").write_text("keep state")
        with TuiMcp() as client:
            session = client.open(
                "empty", workspace=str(workspace), state_dir=str(state_dir)
            )
            try:
                assert_contains(client.screen(session)["text"], "replen /")
            finally:
                client.close(session)
            assert_true(
                (workspace / "keep.txt").is_file(),
                "MCP close must not delete a caller-supplied workspace",
            )
            assert_true(
                (state_dir / "keep.txt").is_file(),
                "MCP close must not delete a caller-supplied state_dir",
            )
    finally:
        shutil.rmtree(directory, ignore_errors=True)


@test("cleanup: Ctrl-C exits cleanly, restores alternate screen and removes temp dirs")
def _():
    with TuiMcp() as client:
        session = client.open("streaming")
        state = client.state(session)
        state_dir = Path(state["state_dir"])
        workspace = Path(state["workspace"])
        client.keys(session, keys=["ctrl+c"])
        done = client.wait(session, exit=True, timeout_ms=3000)
        assert_true(done["process"]["exit_code"] == 0, str(done["process"]))
        screen = client.screen(session)
        assert_true(
            screen["screen"]["alternate_screen"] is False, "alternate screen restored"
        )
        client.close(session)
        assert_true(not state_dir.exists(), "state dir removed")
        assert_true(not workspace.exists(), "workspace removed")

        session = client.open("streaming")
        client.keys(session, keys=["esc"])
        client.wait(session, text="Stopped")
        assert_true(client.actions(session)[-1]["type"] == "cancel")
        client.keys(session, keys=["ctrl+c"])
        client.wait(session, exit=True)


@test("composer grows vertically for long and multiline drafts and caps/scrolls")
def _():
    with TuiMcp() as client:
        session = client.open("empty", cols=80, rows=24)
        try:
            base = client.screen(session)["text"]
            base_top = next(
                i for i, line in enumerate(base.splitlines()) if "┌" in line
            )
            client.keys(session, text="wrap " * 40)
            grown = client.wait(session, text="wrap")
            top = next(
                i for i, line in enumerate(grown["text"].splitlines()) if "┌" in line
            )
            assert_true(top < base_top, f"composer did not grow: {base_top} -> {top}")
            wrap_lines = [
                line
                for line in grown["text"].splitlines()
                if "wrap" in line and "│" in line
            ]
            assert_true(
                len(wrap_lines) >= 2, f"long draft must wrap across rows: {wrap_lines}"
            )
            client.screenshot(session, "composer-grow-long")
            client.keys(session, keys=["ctrl+u"])
            client.wait(session, text="Message the agent")
            client.keys(session, text="first")
            client.keys(session, keys=["alt+enter"])
            client.keys(session, text="second")
            two = client.wait(session, text="second▏")
            assert_contains(two["text"], "first")
            rows = two["text"].splitlines()
            assert_true(
                any("first" in l for l in rows) and any("second▏" in l for l in rows),
                "Alt-Enter newline rows",
            )
            client.keys(session, keys=["enter"])
            action = wait_action(client, session, "submit")
            assert_true(action.get("text") == "first\nsecond", str(action))
            client.wait(session, text="Message the agent")
            paste = "\n".join(f"line-{i}" for i in range(20))
            client.keys(session, paste=paste)
            capped = client.wait(session, text="line-19▏")
            top2 = next(
                i for i, line in enumerate(capped["text"].splitlines()) if "┌" in line
            )
            assert_true(
                top2 >= 3, "composer height is capped to keep transcript visible"
            )
            client.screenshot(session, "composer-grow-capped")
        finally:
            client.close(session)


@test("Ctrl-P sessions manager, grouped theme/style pickers and providers flow")
def _():
    import re

    with TuiMcp() as client:
        session = client.open("showcase", cols=120, rows=36)
        try:
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="sessions")
            client.keys(session, keys=["enter"])
            grouped = client.wait(
                session, regex=r"── Today(?: - [0-9]{4}-[0-9]{2}-[0-9]{2})? ──"
            )
            assert_contains(grouped["text"], "── Yesterday")
            client.keys(session, keys=["/"])
            client.keys(session, text="flaky")
            client.wait(session, text="Filter: flaky")
            client.keys(session, keys=["enter"])
            client.wait(session, text="› flaky")
            filtered = client.screen(session)
            assert_absent(
                modal_text(filtered["text"], "Sessions"), "Review parser patch"
            )
            client.keys(session, keys=["enter"])
            client.wait(session, text="Selected session: Investigate flaky test")
            client.screenshot(session, "palette-sessions-menu")
            client.wait(session, text="── Today", timeout_ms=1) if False else None
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="sessions")
            client.keys(session, keys=["enter"])
            client.wait(session, regex=r"── Today(?: - [0-9]{4}-[0-9]{2}-[0-9]{2})? ──")
            client.keys(session, keys=["/"])
            client.keys(session, text="review")
            client.wait(session, text="Filter: review")
            client.keys(session, keys=["enter"])
            client.wait(session, text="› review")
            client.keys(session, keys=["d"])
            client.wait(session, text="Press d again")
            assert_true(
                not any(
                    a.get("type") == "delete_session" for a in client.actions(session)
                ),
                "first d must only arm deletion",
            )
            client.keys(session, keys=["d"])
            deleted = wait_action(client, session, "delete_session")
            assert_true(deleted.get("session") == "sess_review", str(deleted))
            client.wait(session, absent="Review parser patch")
            client.keys(session, keys=["esc"])
            client.wait(session, absent="Sessions")
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="sessions")
            client.keys(session, keys=["enter"])
            client.wait(session, regex=r"── Today(?: - [0-9]{4}-[0-9]{2}-[0-9]{2})? ──")
            client.keys(session, keys=["n"])
            wait_action(client, session, "new_session")
            snapshot = client.fixture(session, "snapshot")["snapshot"]
            title = snapshot["session"]["title"]
            assert_true(
                re.search(r"replen-workspace - New session", title),
                title,
            )

            # Grouped theme picker
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="theme: choose")
            client.keys(session, keys=["enter"])
            client.wait(session, text="Select theme (live preview)")
            client.keys(session, keys=["home"])
            themed = client.wait(session, text="── Dark themes ──")
            assert_contains(themed["text"], "Dark themes")
            client.keys(session, keys=["down", "enter"])
            client.wait(session, absent="Select theme (live preview)")
            client.screenshot(session, "palette-themes-grouped")

            # Grouped style picker
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="style: choose")
            client.keys(session, keys=["enter"])
            client.wait(session, text="Select skin layout")
            client.keys(session, keys=["home"])
            styled = client.wait(session, text="── Dark styles ──")
            assert_contains(styled["text"], "Dark styles")
            client.screenshot(session, "palette-styles-grouped")
            client.keys(session, keys=["esc"])
            client.wait(session, absent="Select skin layout")

            # Providers: known provider, masked secure key, automatic discovery
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="providers")
            client.keys(session, keys=["enter"])
            client.wait(session, text="Refuseless")
            client.screenshot(session, "palette-providers")
            client.keys(session, keys=["enter"])
            key_prompt = client.wait(session, text="API key (masked")
            client.keys(session, text="sk-super-secret-key")
            masked = client.wait(session, text="••••")
            assert_absent(masked["text"], "sk-super-secret-key")
            client.keys(session, keys=["enter"])
            discovered = client.wait(session, text="Discovered models for refuseless")
            assert_contains(discovered["text"], "deepseek-v4.1-flash-1214")
            actions = client.actions(session)
            connect = [a for a in actions if a.get("type") == "provider_connect"]
            assert_true(
                connect and connect[-1].get("api_key") == "***", str(actions[-3:])
            )
            assert_absent(str(actions), "sk-super-secret-key")
            client.screenshot(session, "palette-provider-models")
            client.keys(session, keys=["enter"])
            wait_action(client, session, "set_model")
            client.wait(session, absent="Discovered models for refuseless")

            # Custom provider flow with endpoint, key and discovered models
            client.keys(session, keys=["ctrl+p"])
            client.wait(session, text="Command palette")
            client.keys(session, text="providers")
            client.keys(session, keys=["enter"])
            client.wait(session, text="Refuseless")
            client.keys(session, keys=["c"])
            client.wait(session, text="Custom provider id")
            client.keys(session, text="myendpoint")
            client.keys(session, keys=["enter"])
            client.wait(session, text="Base URL")
            client.keys(session, keys=["ctrl+u"])
            client.keys(session, text="fixture://custom")
            client.keys(session, keys=["enter"])
            client.wait(session, text="API key (masked")
            client.keys(session, text="sk-custom")
            client.keys(session, keys=["enter"])
            custom = client.wait(session, text="Discovered models for myendpoint")
            assert_contains(custom["text"], "myendpoint-reasoner")
            client.screenshot(session, "palette-provider-custom-models")
            client.keys(session, keys=["esc"])
        finally:
            client.close(session)


@test(
    "workspace session tabs, bottom workspace path, plugin sidebar and session naming"
)
def _():
    with TuiMcp() as client:
        session = client.open("showcase", cols=120, rows=36)
        try:
            text = client.screen(session)["text"]
            assert_true(text.count("Plugins") == 1, f"duplicate plugin panel:\n{text}")
            assert_true(
                text.count("/workspace/replen") == 1,
                f"duplicate workspace path:\n{text}",
            )
            assert_true(
                "SESSIONS" not in text, f"duplicate sidebar session list:\n{text}"
            )
            assert_true("ctx 42" not in text, f"duplicate footer context:\n{text}")
            lines = text.splitlines()
            tab_row = next(
                i
                for i, line in enumerate(lines)
                if "Fix streamed parser" in line
                and "Review parser patch" in line
                and "Investigate flaky" in line
            )
            col = lines[tab_row].index("Review parser patch")
            client.mouse(session, "move", col + 2, tab_row + 1)
            card = client.wait(session, text="id: sess_review")
            assert_contains(card["text"], "Review parser patch")
            assert_contains(card["text"], "branch: main")
            assert_contains(card["text"], "agent: implementer")
            assert_contains(card["text"], "workspace: /workspace/replen")
            client.screenshot(session, "session-tab-hover-card")
            client.mouse(session, "move", 1, 30)
            client.wait(session, absent="id: sess_review")
            for attempt in range(2):
                client.mouse(session, "click", col + 2, tab_row + 1)
                try:
                    wait_until(
                        lambda: (
                            (client.actions(session) or [{}])[-1]
                            == {"type": "select_session", "session": "sess_review"}
                        ),
                        1.5,
                        "Review tab click action",
                    )
                    break
                except AssertionError:
                    if attempt:
                        raise
            hide_tab_hover(client, session, "id: sess_review")
            client.wait(session, text="Selected session: Review parser patch")
            assert_true(
                client.actions(session)[-1]
                == {"type": "select_session", "session": "sess_review"},
                str(client.actions(session)[-1]),
            )

            before_new = client.fixture(session, "snapshot")["snapshot"]
            before_new_ids = [item["id"] for item in before_new["open_sessions"]]
            client.keys(session, keys=["ctrl+n"])
            wait_action(client, session, "new_session")
            created = client.fixture(session, "snapshot")["snapshot"]
            created_ids = [item["id"] for item in created["open_sessions"]]
            assert_true(
                created_ids[: len(before_new_ids)] == before_new_ids,
                f"new session must append right: {created_ids}",
            )
            assert_true(len(created_ids) == len(before_new_ids) + 1, str(created_ids))
            created_tab = created["open_sessions"][-1]
            assert_true(created_tab["id"] == created["session"]["id"], str(created_tab))
            for field in ("branch", "model", "agent", "workspace", "context"):
                assert_true(
                    field in created_tab, f"new tab lacks {field}: {created_tab}"
                )

            # The bottom row shows the absolute workspace path; clicking it
            # opens the new-session-elsewhere dialog.
            text = client.screen(session)["text"]
            lines = text.splitlines()
            path_row = next(
                i for i, line in enumerate(lines) if "/workspace/replen" in line
            )
            path_col = lines[path_row].rfind("/workspace/replen")
            client.mouse(session, "click", path_col + 2, path_row + 1)
            client.wait(session, text="New session in workspace")
            client.keys(session, keys=["ctrl+u"])
            client.keys(session, text="/tmp/opencode/other-workspace")
            client.keys(session, keys=["enter"])
            action = wait_action(client, session, "new_session")
            assert_true(
                action.get("workspace") == "/tmp/opencode/other-workspace", str(action)
            )
            client.wait(session, absent="New session in workspace")
            snapshot = client.fixture(session, "snapshot")["snapshot"]
            assert_true(
                snapshot["session"]["title"].startswith("replen-workspace - "),
                snapshot["session"]["title"],
            )

            # Plugin content lives in tabs now; the default layout has no sidebar.
            screen = client.screen(session)["text"]
            for needle in ["Subagents", "Plugins", "MCP"]:
                assert_contains(screen, needle)
            assert_absent(screen, "replen-tui-panel")
            client.keys(session, keys=["alt+6"])
            plugin_tab = client.wait(session, text="replen-tui-panel")
            assert_contains(plugin_tab["text"], "replen-ui")
            client.keys(session, keys=["alt+1"])

            # First prompt replaces the placeholder topic with a generated one
            fresh = client.open(
                "empty",
                cols=120,
                rows=36,
                env={"REPLEN_REDUCED_MOTION": "1"},
            )
            try:
                before_new = client.screen(fresh)["text"]
                client.keys(fresh, keys=["ctrl+n"])
                wait_action(client, fresh, "new_session")
                wait_screen_change(client, fresh, before_new, "fresh new session")
                client.keys(fresh, text="fix flaky parser test")
                client.keys(fresh, keys=["enter"])
                wait_action(client, fresh, "submit")
                snapshot = client.fixture(fresh, "snapshot")["snapshot"]
                title = snapshot["session"]["title"]
                assert_true("Fix flaky parser test" in title, title)
                assert_true(" D" in title and " @ " in title, title)

                # Naming template is configurable through the Go plugin control document
                control = snapshot.get("plugin_control") or {}
                control["session_naming"] = {
                    "template": "{topic} ~ {workspace} ~ D{day} ~ {time}"
                }
                client.fixture(fresh, "patch_state", patch={"plugin_control": control})
                before_new = client.screen(fresh)["text"]
                client.keys(fresh, keys=["ctrl+n"])
                wait_action(client, fresh, "new_session")
                wait_screen_change(
                    client, fresh, before_new, "custom naming new session"
                )
                snapshot = client.fixture(fresh, "snapshot")["snapshot"]
                custom = snapshot["session"]["title"]
                assert_true(
                    custom.startswith("New session ~ replen-workspace ~ D"), custom
                )
                assert_true(" ~ " in custom, custom)

                # A model-generated topic from the fixture provider is composed
                # through the Go plugin template.
                control["session_naming"] = {
                    "template": "{topic} ~ {workspace} ~ D{day} ~ {time}",
                    "model_topic": "Parser flakiness triage",
                }
                client.fixture(fresh, "patch_state", patch={"plugin_control": control})
                client.keys(fresh, text="fix flaky parser test")
                client.keys(fresh, keys=["enter"])
                wait_action(client, fresh, "submit")
                snapshot = client.fixture(fresh, "snapshot")["snapshot"]
                model_title = snapshot["session"]["title"]
                assert_true(
                    model_title.startswith(
                        "Parser flakiness triage ~ replen-workspace ~ D"
                    ),
                    model_title,
                )
                assert_true(
                    snapshot["session"].get("title_source") == "model",
                    str(snapshot["session"]),
                )

                # A model error falls back to the deterministic prompt topic.
                control["session_naming"] = {
                    "template": "{topic} ~ {workspace} ~ D{day} ~ {time}",
                    "model_error": True,
                }
                client.fixture(fresh, "patch_state", patch={"plugin_control": control})
                before_new = client.screen(fresh)["text"]
                client.keys(fresh, keys=["ctrl+n"])
                wait_action(client, fresh, "new_session")
                wait_screen_change(client, fresh, before_new, "fallback new session")
                client.keys(fresh, text="fix flaky parser test")
                client.keys(fresh, keys=["enter"])
                wait_action(client, fresh, "submit")
                snapshot = client.fixture(fresh, "snapshot")["snapshot"]
                fallback_title = snapshot["session"]["title"]
                assert_true(
                    fallback_title.startswith(
                        "Fix flaky parser test ~ replen-workspace ~ D"
                    ),
                    fallback_title,
                )
                assert_true(
                    snapshot["session"].get("title_source") == "fallback",
                    str(snapshot["session"]),
                )
            finally:
                client.close(fresh)
        finally:
            client.close(session)


@test(
    "real daemon kernel auto-start, persistence, crash popup, restart and start-error popup"
)
def _():
    import signal
    import urllib.request

    state_dir = Path(
        tempfile.mkdtemp(prefix="replen-mcp-kernel-state-", dir="/tmp/opencode")
    )
    workspace = Path(
        tempfile.mkdtemp(prefix="replen-mcp-kernel-ws-", dir="/tmp/opencode")
    )
    (workspace / ".replen").mkdir()
    source_ws = ROOT / ".replen" / "workspace.toml"
    if source_ws.is_file():
        shutil.copy(source_ws, workspace / ".replen" / "workspace.toml")
    port = free_port()
    env = {
        "REPLEN_DAEMON": str(DAEMON),
        "REPLEN_PORT": str(port),
        "REPLEN_PYTHON_PATH": str(PYTHON_PATH),
        "REPLEN_SANDBOX_EXEC": str(SANDBOX),
    }
    daemon_pids = []
    try:
        with TuiMcp() as client:
            opened = client.tool(
                "tui_open",
                {
                    "state_dir": str(state_dir),
                    "workspace": str(workspace),
                    "env": env,
                    "cols": 120,
                    "rows": 36,
                },
            )
            sid = opened["session_id"]
            try:
                client.wait(sid, text="replen /", timeout_ms=15000)
                info = json.loads((state_dir / "server.json").read_text())
                daemon_pids.append(info["pid"])
                url = info["url"]
                kernel = None
                for _ in range(80):
                    snap = json.loads(
                        urllib.request.urlopen(url + "/api/state", timeout=3).read()
                    )
                    kernel = snap.get("kernel")
                    if (
                        kernel
                        and kernel.get("state") == "running"
                        and kernel.get("pid")
                    ):
                        break
                    time.sleep(0.15)
                assert_true(
                    kernel and kernel.get("state") == "running" and kernel.get("pid"),
                    f"kernel did not auto-start: {kernel}",
                )
                first_pid = kernel["pid"]

                def act(action):
                    req = urllib.request.Request(
                        url + "/api/action",
                        data=json.dumps(action).encode(),
                        headers={
                            "Content-Type": "application/json",
                            "X-Replen-UI": "1",
                        },
                        method="POST",
                    )
                    return json.loads(urllib.request.urlopen(req, timeout=10).read())

                act(
                    {
                        "type": "repl",
                        "code": "persisted = 41\nshow(str(persisted))\npersisted",
                    }
                )
                time.sleep(1.0)
                act({"type": "repl", "code": "show(str(persisted + 1))\npersisted + 1"})
                time.sleep(1.0)
                snap = json.loads(
                    urllib.request.urlopen(url + "/api/state", timeout=3).read()
                )
                cells = [
                    b for b in snap.get("transcript", []) if b.get("type") == "cell"
                ]
                assert_true(
                    len(cells) == 2 and all(c.get("state") == "ok" for c in cells),
                    str(cells),
                )
                assert_contains(
                    str(cells[-1].get("result", "")) + str(cells[-1].get("stdout", "")),
                    "42",
                )
                os.kill(first_pid, signal.SIGKILL)
                crashed = client.wait(sid, text="Kernel crashed", timeout_ms=8000)
                assert_contains(crashed["text"], "kernel crashed")
                assert_contains(crashed["text"], "restarts: 1")
                client.screenshot(sid, "kernel-crash-popup")
                client.keys(sid, keys=["esc"])
                client.wait(sid, absent="Kernel crashed", timeout_ms=3000)
                restarted = None
                for _ in range(40):
                    snap = json.loads(
                        urllib.request.urlopen(url + "/api/state", timeout=3).read()
                    )
                    restarted = snap.get("kernel")
                    if (
                        restarted
                        and restarted.get("state") == "running"
                        and restarted.get("pid") not in (None, first_pid)
                    ):
                        break
                    time.sleep(0.15)
                assert_true(
                    restarted and restarted.get("pid") not in (None, first_pid),
                    str(restarted),
                )
                # Real-daemon session naming honours the Go plugin template when
                # the new session is created through the TUI's Ctrl-N key.
                act(
                    {
                        "type": "plugin_control",
                        "action": {
                            "type": "configure_naming",
                            "template": "{topic} ~ {workspace} ~ D{day}",
                        },
                    }
                )
                client.keys(sid, keys=["ctrl+n"])
                title = ""
                for _ in range(40):
                    named = json.loads(
                        urllib.request.urlopen(url + "/api/state", timeout=3).read()
                    )
                    title = named["session"]["title"]
                    if title.startswith("New session ~ ") and " ~ D" in title:
                        break
                    time.sleep(0.08)
                assert_true(
                    title.startswith("New session ~ ") and " ~ D" in title, title
                )
            finally:
                client.close(sid)
        time.sleep(0.2)
        # Start-error popup: a missing sandbox launcher is reported in a popup.
        state2 = Path(
            tempfile.mkdtemp(prefix="replen-mcp-kernelerr-state-", dir="/tmp/opencode")
        )
        workspace2 = Path(
            tempfile.mkdtemp(prefix="replen-mcp-kernelerr-ws-", dir="/tmp/opencode")
        )
        (workspace2 / ".replen").mkdir()
        if source_ws.is_file():
            shutil.copy(source_ws, workspace2 / ".replen" / "workspace.toml")
        port2 = free_port()
        env2 = dict(env)
        env2["REPLEN_PORT"] = str(port2)
        env2["REPLEN_SANDBOX_EXEC"] = "/nonexistent/replen-sandbox-exec"
        try:
            with TuiMcp() as client:
                opened = client.tool(
                    "tui_open",
                    {
                        "state_dir": str(state2),
                        "workspace": str(workspace2),
                        "env": env2,
                        "cols": 120,
                        "rows": 36,
                    },
                )
                sid = opened["session_id"]
                try:
                    popped = client.wait(sid, text="Kernel error", timeout_ms=10000)
                    assert_contains(popped["text"], "sandbox launcher is unavailable")
                    client.screenshot(sid, "kernel-start-error-popup")
                finally:
                    client.close(sid)
            try:
                info2 = json.loads((state2 / "server.json").read_text())
                daemon_pids.append(info2["pid"])
            except Exception:
                pass
        finally:
            shutil.rmtree(state2, ignore_errors=True)
            shutil.rmtree(workspace2, ignore_errors=True)
    finally:
        for pid in daemon_pids:
            try:
                os.kill(pid, signal.SIGTERM)
            except Exception:
                pass
        shutil.rmtree(state_dir, ignore_errors=True)
        shutil.rmtree(workspace, ignore_errors=True)


@test(
    "real daemon generates AI session topics with template and deterministic fallback"
)
def _():
    import re
    import signal
    import threading
    import urllib.request
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

    class ModelHandler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length)
            try:
                payload = json.loads(raw)
            except Exception:
                payload = {}
            texts = []
            for message in (
                payload.get("messages", []) if isinstance(payload, dict) else []
            ):
                content = message.get("content")
                if isinstance(content, str):
                    texts.append(content)
                elif isinstance(content, list):
                    for part in content:
                        if isinstance(part, dict) and isinstance(part.get("text"), str):
                            texts.append(part["text"])
            is_title = any("You name coding sessions" in text for text in texts)
            if is_title:
                with self.server.lock:
                    self.server.title_requests += 1
                    fail = self.server.fail_title
                if fail:
                    body = b'{"error":"title model unavailable"}'
                    self.send_response(503)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                    return
                content = "Parser Regression Triage"
            else:
                content = "PONG"
            body = (
                "data: "
                + json.dumps({"choices": [{"delta": {"content": content}}]})
                + "\n\n"
                + "data: "
                + json.dumps(
                    {
                        "choices": [{"delta": {}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 10, "completion_tokens": 3},
                    }
                )
                + "\n\n"
                + "data: [DONE]\n\n"
            ).encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    server = ThreadingHTTPServer(("127.0.0.1", 0), ModelHandler)
    server.daemon_threads = True
    server.fail_title = False
    server.title_requests = 0
    server.lock = threading.Lock()
    provider_port = server.server_address[1]
    server_thread = threading.Thread(target=server.serve_forever, daemon=True)
    server_thread.start()

    state_dir = Path(
        tempfile.mkdtemp(prefix="replen-mcp-ai-naming-state-", dir="/tmp/opencode")
    )
    workspace = Path(
        tempfile.mkdtemp(prefix="replen-mcp-ai-naming-ws-", dir="/tmp/opencode")
    )
    workspace_name = workspace.name
    (workspace / ".replen").mkdir()
    global_home = Path(os.environ["REPLEN_HOME"])
    global_home.mkdir(parents=True, exist_ok=True)
    (global_home / "permissions.toml").write_text(
        '[permissions]\nallow = ["model.call:*", "net.http:**"]\n'
    )
    (global_home / "config.toml").write_text(
        "schema_version = 1\n"
        "[providers.catalog.local-fixture]\n"
        'kind = "local"\n'
        f'base_url = "http://127.0.0.1:{provider_port}/v1"\n'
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
    (workspace / ".replen" / "workspace.toml").write_text(
        'version = "1.0"\n'
        "[workspace]\n"
        'name = "ai-naming-fixture"\n'
        f'state_dir = "{state_dir}"\n'
    )
    port = free_port()
    env = {
        "REPLEN_DAEMON": str(DAEMON),
        "REPLEN_PORT": str(port),
        "REPLEN_PYTHON_PATH": str(PYTHON_PATH),
        "REPLEN_SANDBOX_EXEC": str(SANDBOX),
    }
    daemon_pids = []
    try:
        with TuiMcp() as client:
            opened = client.tool(
                "tui_open",
                {
                    "state_dir": str(state_dir),
                    "workspace": str(workspace),
                    "env": env,
                    "cols": 120,
                    "rows": 34,
                },
            )
            sid = opened["session_id"]
            try:
                client.wait(sid, text="replen /", timeout_ms=15000)
                info = json.loads((state_dir / "server.json").read_text())
                daemon_pids.append(info["pid"])
                url = info["url"]

                def state():
                    return json.loads(
                        urllib.request.urlopen(url + "/api/state", timeout=10).read()
                    )

                def act(action):
                    req = urllib.request.Request(
                        url + "/api/action",
                        data=json.dumps(action).encode(),
                        headers={
                            "Content-Type": "application/json",
                            "X-Replen-UI": "1",
                        },
                        method="POST",
                    )
                    return json.loads(urllib.request.urlopen(req, timeout=10).read())

                def wait_title(pattern, timeout=12.0):
                    deadline = time.time() + timeout
                    last = None
                    last_error = None
                    while time.time() < deadline:
                        try:
                            last = state().get("session", {}).get("title", "")
                            last_error = None
                        except Exception as error:
                            last_error = error
                            time.sleep(0.08)
                            continue
                        if re.match(pattern, last):
                            return last
                        time.sleep(0.08)
                    detail = f" ({last_error})" if last_error else ""
                    raise AssertionError(
                        f"title {last!r} did not match {pattern!r}{detail}"
                    )

                # Default template: <workspace> DXXX @ HH:MM - AI topic
                initial = state()["session"]["title"]
                assert_true(
                    re.match(
                        rf"^{re.escape(workspace_name)} - New session$",
                        initial,
                    ),
                    initial,
                )
                client.keys(sid, text="fix flaky parser test")
                client.wait(sid, text="fix flaky parser test")
                client.keys(sid, keys=["enter"])
                default_title = wait_title(
                    rf"^{re.escape(workspace_name)} - Parser Regression Triage$"
                )
                assert_true(server.title_requests == 1, server.title_requests)

                # Go plugin template composed with the AI topic
                act(
                    {
                        "type": "plugin_control",
                        "action": {
                            "type": "configure_naming",
                            "template": "{topic} ~ {workspace} ~ D{day}",
                        },
                    }
                )
                before_new = client.screen(sid)["text"]
                client.keys(sid, keys=["ctrl+n"])
                placeholder = wait_title(
                    rf"^New session ~ {re.escape(workspace_name)} ~ D\d{{3}}$"
                )
                assert_true("New session ~ " in placeholder, placeholder)
                wait_screen_change(client, sid, before_new, "topic new session")
                client.wait(sid, text="START HERE", timeout_ms=4000)
                time.sleep(0.15)
                client.keys(sid, text="fix flaky parser test")
                client.wait(sid, text="fix flaky parser test")
                client.keys(sid, keys=["enter"])
                model_title = wait_title(
                    rf"^Parser Regression Triage ~ {re.escape(workspace_name)} ~ D\d{{3}}$"
                )
                assert_true(server.title_requests == 2, server.title_requests)
                client.screenshot(sid, "real-daemon-ai-topic")

                # Deterministic fallback when the title model request fails
                with server.lock:
                    server.fail_title = True
                before_new = client.screen(sid)["text"]
                client.keys(sid, keys=["ctrl+n"])
                wait_title(rf"^New session ~ {re.escape(workspace_name)} ~ D\d{{3}}$")
                wait_screen_change(client, sid, before_new, "real daemon new session")
                client.wait(sid, text="START HERE", timeout_ms=4000)
                time.sleep(0.15)
                client.keys(sid, text="fix flaky parser test")
                client.wait(sid, text="fix flaky parser test")
                client.keys(sid, keys=["enter"])
                fallback_title = wait_title(
                    rf"^Fix flaky parser test ~ {re.escape(workspace_name)} ~ D\d{{3}}$"
                )
                assert_true(server.title_requests >= 3, server.title_requests)
                assert_true(default_title and model_title and fallback_title)
            finally:
                client.close(sid)
    finally:
        for pid in daemon_pids:
            try:
                os.kill(pid, signal.SIGTERM)
            except Exception:
                pass
        server.shutdown()
        server.server_close()
        shutil.rmtree(state_dir, ignore_errors=True)
        shutil.rmtree(workspace, ignore_errors=True)


@test(
    "real daemon TUI interactions: session CRUD, tabs, styles, plugins, providers and prompt"
)
def _():
    import signal
    import urllib.request

    state_dir = Path(
        tempfile.mkdtemp(prefix="replen-mcp-tui-real-state-", dir="/tmp/opencode")
    )
    workspace = Path(
        tempfile.mkdtemp(prefix="replen-mcp-tui-real-ws-", dir="/tmp/opencode")
    )
    port = free_port()
    env = {
        "REPLEN_DAEMON": str(DAEMON),
        "REPLEN_PORT": str(port),
        "REPLEN_PYTHON_PATH": str(PYTHON_PATH),
        "REPLEN_SANDBOX_EXEC": str(SANDBOX),
    }
    daemon_pids = []
    try:
        with TuiMcp() as client:
            opened = client.tool(
                "tui_open",
                {
                    "state_dir": str(state_dir),
                    "workspace": str(workspace),
                    "env": env,
                    "cols": 160,
                    "rows": 40,
                },
            )
            sid = opened["session_id"]
            try:
                client.wait(sid, text="replen /", timeout_ms=15000)
                info = json.loads((state_dir / "server.json").read_text())
                daemon_pids.append(info["pid"])
                url = info["url"]

                def snapshot():
                    return json.loads(
                        urllib.request.urlopen(url + "/api/state", timeout=3).read()
                    )

                def wait_state(predicate, label, timeout=6.0):
                    deadline = time.time() + timeout
                    last = None
                    while time.time() < deadline:
                        last = snapshot()
                        if predicate(last):
                            return last
                        time.sleep(0.06)
                    detail = {
                        "status": last.get("status"),
                        "paused": last.get("paused"),
                        "queue": last.get("queue"),
                        "users": [
                            block.get("text")
                            for block in last.get("transcript", [])
                            if block.get("type") == "user"
                        ],
                    }
                    raise AssertionError(f"{label}: {json.dumps(detail)[:1600]}")

                def assert_clean():
                    text = client.screen(sid)["text"]
                    for bad in (
                        "unknown action",
                        "unknown_action",
                        "invalid_style",
                        "kernel.not_running",
                    ):
                        assert_absent(text, bad, f"TUI error banner:\n{text}")
                    assert_true(
                        not any(
                            line.lstrip().startswith("! ") for line in text.splitlines()
                        ),
                        f"TUI error banner:\n{text}",
                    )

                def wait_new_tab_rendered(label):
                    deadline = time.time() + 8.0
                    last = None
                    while time.time() < deadline:
                        last = client.screen(sid)["text"]
                        if last.count("New session") >= 2:
                            return
                        time.sleep(0.06)
                    raise AssertionError(
                        f"TUI did not render {label}: {(last or '')[:400]}"
                    )

                def rename_active(title):
                    client.keys(sid, keys=["alt+r"])
                    client.wait(sid, text="Rename session")
                    client.keys(sid, keys=["ctrl+u"])
                    client.keys(sid, text=title)
                    client.wait(sid, text=title)
                    client.keys(sid, keys=["enter"])
                    client.wait(sid, absent="Rename session")
                    wait_state(
                        lambda d: d.get("session", {}).get("title") == title,
                        f"rename to {title}",
                    )
                    assert_clean()

                # Session create, rename and delete through TUI keys. New
                # sessions append their tab on the right and become active.
                initial = wait_state(
                    lambda d: len(d.get("sessions", [])) == 1, "initial session"
                )
                initial_ids = [item["id"] for item in initial["open_sessions"]]
                client.keys(sid, keys=["ctrl+n"])
                first_new = wait_state(
                    lambda d: (
                        len(d.get("open_sessions", [])) == 2
                        and d.get("session", {}).get("id")
                        == d["open_sessions"][-1].get("id")
                    ),
                    "Ctrl-N new session",
                )
                first_ids = [item["id"] for item in first_new["open_sessions"]]
                assert_true(
                    first_ids[:-1] == initial_ids
                    and first_ids[-1] == first_new["session"]["id"],
                    f"first new tab must append right: {first_ids}",
                )
                # Wait for the TUI itself to render the new tab before renaming;
                # polling the daemon directly can race the TUI's own snapshot.
                wait_new_tab_rendered("the first new tab")
                assert_clean()
                rename_active("Alpha")
                client.wait(sid, text="Alpha")

                client.keys(sid, keys=["ctrl+n"])
                second_new = wait_state(
                    lambda d: (
                        len(d.get("open_sessions", [])) == 3
                        and d.get("session", {}).get("id")
                        == d["open_sessions"][-1].get("id")
                    ),
                    "second Ctrl-N new session",
                )
                second_ids = [item["id"] for item in second_new["open_sessions"]]
                assert_true(
                    second_ids[:-1] == first_ids
                    and second_ids[-1] == second_new["session"]["id"],
                    f"second new tab must append right: {second_ids}",
                )
                wait_new_tab_rendered("the second new tab")
                rename_active("Beta")

                # Palette sessions manager: filter (no n/d command letters), then delete.
                client.keys(sid, keys=["ctrl+p"])
                client.wait(sid, text="Command palette")
                client.keys(sid, text="sessions")
                client.keys(sid, keys=["enter"])
                client.wait(sid, regex=r"── Today(?: - [0-9]{4}-[0-9]{2}-[0-9]{2})? ──")
                client.keys(sid, keys=["/"])
                client.keys(sid, text="Alpha")
                client.wait(sid, text="Filter: Alpha")
                client.keys(sid, keys=["enter"])
                client.wait(sid, text="› Alpha")
                client.keys(sid, keys=["d"])
                client.wait(sid, text="Press d again")
                client.keys(sid, keys=["d"])
                wait_state(
                    lambda d: len(d.get("sessions", [])) == 2, "palette delete_session"
                )
                client.keys(sid, keys=["esc"])
                client.wait(sid, absent="Sessions")
                client.wait(sid, absent="Alpha")
                assert_clean()

                # Alt-X confirm modal deletes the active session.
                client.keys(sid, keys=["alt+x"])
                client.wait(sid, text="Delete session")
                client.keys(sid, keys=["enter"])
                wait_state(
                    lambda d: len(d.get("sessions", [])) == 1, "Alt-X delete_session"
                )
                client.wait(sid, absent="Beta")
                assert_clean()

                # Top workspace session tabs respond to mouse clicks.
                client.keys(sid, keys=["ctrl+n"])
                wait_state(lambda d: len(d.get("sessions", [])) == 2, "new tab 1")
                wait_new_tab_rendered("new tab 1")
                rename_active("Alpha")
                client.keys(sid, keys=["ctrl+n"])
                wait_state(lambda d: len(d.get("sessions", [])) == 3, "new tab 2")
                wait_new_tab_rendered("new tab 2")
                rename_active("Beta")
                text = client.wait(sid, text="Alpha")["text"]
                lines = text.splitlines()
                row = next(
                    i
                    for i, line in enumerate(lines)
                    if "Alpha" in line and "Beta" in line and "+ new" in line
                )
                for title in ("Alpha", "Beta"):
                    col = lines[row].index(title)
                    client.mouse(sid, "click", col + 2, row + 1)
                    wait_state(
                        lambda d, title=title: (
                            d.get("session", {}).get("title") == title
                        ),
                        f"tab click {title}",
                    )
                    assert_clean()

                # Closing a tab keeps the living session; reopening from the
                # palette restores the tab at its previous index through the
                # real daemon action.
                before_close = snapshot()
                before_close_ids = [
                    item["id"] for item in before_close["open_sessions"]
                ]
                closing_id = before_close["session"]["id"]
                client.keys(sid, keys=["alt+w"])
                closed = wait_state(
                    lambda d: len(d.get("open_sessions", [])) == 2,
                    "Alt-W close session tab",
                )
                assert_true(
                    len(closed.get("sessions", [])) == 3,
                    "closing a tab must keep the living session",
                )
                assert_clean()
                client.keys(sid, keys=["ctrl+p"])
                client.wait(sid, text="Command palette")
                client.keys(sid, text="reopen closed session tab")
                client.keys(sid, keys=["enter"])
                restored = wait_state(
                    lambda d: len(d.get("open_sessions", [])) == 3,
                    "palette reopen closed session tab",
                )
                restored_ids = [item["id"] for item in restored["open_sessions"]]
                assert_true(
                    restored_ids == before_close_ids,
                    f"reopen must restore previous index: {restored_ids} vs {before_close_ids}",
                )
                assert_clean()

                # Style cycling stays on Pulse without invalid_style.
                client.keys(sid, keys=["alt+s"])
                wait_state(
                    lambda d: d.get("style") == "pulse",
                    "pulse style cycle",
                )
                assert_clean()

                # Palette plugin style/theme and plugin keybindings in daemon mode.
                client.keys(sid, keys=["ctrl+p"])
                client.wait(sid, text="Command palette")
                client.keys(sid, text="plugin style pulse")
                client.wait(sid, text="Plugin style: Pulse")
                client.keys(sid, keys=["enter"])
                wait_state(
                    lambda d: d.get("style") == "pulse",
                    "palette plugin style",
                )
                assert_clean()
                client.keys(sid, keys=["ctrl+p"])
                client.wait(sid, text="Command palette")
                client.keys(sid, text="plugin theme dracula")
                client.wait(sid, text="Plugin theme: Dracula")
                client.keys(sid, keys=["enter"])
                client.wait(sid, absent="Command palette")
                time.sleep(0.2)
                assert_clean()

                client.keys(sid, keys=["alt+t"])
                client.wait(sid, text="Select theme (live preview)")
                client.keys(sid, keys=["down", "enter"])
                client.wait(sid, absent="Select theme (live preview)")
                assert_clean()
                client.keys(sid, keys=["alt+c"])
                client.wait(sid, text="Plugin controls")
                client.keys(sid, keys=["esc"])
                client.wait(sid, absent="Plugin controls")
                client.keys(sid, keys=["alt+g"])
                time.sleep(0.35)
                assert_clean()

                # Custom provider flow: Ctrl-U clears the prefilled base URL.
                client.keys(sid, keys=["ctrl+p"])
                client.wait(sid, text="Command palette")
                client.keys(sid, text="providers")
                client.keys(sid, keys=["enter"])
                client.wait(sid, text="Refuseless")
                client.keys(sid, keys=["c"])
                client.wait(sid, text="Custom provider id")
                client.keys(sid, text="tui-endpoint")
                client.keys(sid, keys=["enter"])
                client.wait(sid, text="Base URL")
                client.keys(sid, keys=["ctrl+u"])
                client.keys(sid, text="fixture://tui")
                client.wait(sid, text="fixture://tui")
                client.keys(sid, keys=["enter"])
                client.wait(sid, text="API key (masked")
                client.keys(sid, text="sk-tui-secret")
                masked = client.wait(sid, text="••••")
                assert_absent(masked["text"], "sk-tui-secret")
                client.keys(sid, keys=["enter"])
                discovered = client.wait(sid, text="Discovered models for tui-endpoint")
                assert_contains(discovered["text"], "tui-reasoner")
                assert_clean()
                client.keys(sid, keys=["esc"])
                client.wait(sid, absent="Discovered models for tui-endpoint")

                # Footer path mouse click opens the workspace dialog.
                text = client.screen(sid)["text"]
                lines = text.splitlines()
                row = next(i for i, line in enumerate(lines) if str(workspace) in line)
                col = lines[row].rfind(str(workspace))
                client.mouse(sid, "click", col + 2, row + 1)
                client.wait(sid, text="New session in workspace")
                client.keys(sid, keys=["esc"])
                client.wait(sid, absent="New session in workspace")
                assert_clean()

                # Typing, editing and submitting a prompt through TUI keys.
                client.keys(sid, text="helo")
                client.wait(sid, text="helo▏")
                client.keys(sid, keys=["backspace"])
                client.keys(sid, text="lo real tui")
                client.wait(sid, text="hello real tui▏")
                client.keys(sid, keys=["ctrl+u"])
                client.wait(sid, text="Message the agent")
                client.keys(sid, text="hello real tui")
                client.wait(sid, text="hello real tui▏")
                client.keys(sid, keys=["enter"])
                # The optimistic user echo appears while the run is streaming,
                # before the provider answer lands. The answer sits in the
                # collapsed Activity section in Pulse's transcript.
                client.wait(sid, text="hello real tui", timeout_ms=4000)
                client.wait(sid, text="Activity ·", timeout_ms=12000)
                wait_state(
                    lambda d: (
                        d.get("status") == "complete"
                        and "mock response" in json.dumps(d.get("transcript", []))
                    ),
                    "prompt complete",
                )
                assert_clean()

                # /pause holds the harness; a prompt submitted while paused
                # queues as a pending message and /resume dispatches it.
                client.keys(sid, text="/pause")
                client.keys(sid, keys=["enter"])
                client.wait(sid, text="Harness paused")
                wait_state(lambda d: d.get("paused") is True, "harness paused")
                client.keys(sid, text="queued while paused")
                client.keys(sid, keys=["enter"])
                wait_state(
                    lambda d: any(
                        item.get("text") == "queued while paused"
                        for item in d.get("queue", [])
                    ),
                    "prompt queued while paused",
                )
                client.wait(sid, text="You · queued · next model round")
                client.wait(sid, text="queued while paused")
                assert_clean()
                # Switching session tabs and back keeps both the transcript and
                # the pending queue item (the snapshot is per-session state).
                original_session = snapshot()["session"]["id"]
                client.keys(sid, keys=["alt+j"])
                wait_state(
                    lambda d: d.get("session", {}).get("id") != original_session,
                    "switch away from paused session",
                )
                # Wait for the TUI to apply the new session snapshot before
                # sending the inverse shortcut, so the tab walk starts from the
                # new active session instead of racing the state feed.
                client.wait(sid, absent="queued while paused")
                client.wait(sid, absent="hello real tui")
                client.keys(sid, keys=["alt+k"])
                wait_state(
                    lambda d: d.get("session", {}).get("id") == original_session,
                    "switch back to paused session",
                )
                client.wait(sid, text="queued while paused")
                client.wait(sid, text="hello real tui")
                assert_clean()
                client.keys(sid, text="/resume")
                client.keys(sid, keys=["enter"])
                client.wait(sid, absent="Harness paused")
                # A next-round item stays queued until a later model round
                # consumes it; resuming the harness alone does not start a run.
                wait_state(
                    lambda d: (
                        d.get("paused") is False
                        and any(
                            item.get("text") == "queued while paused"
                            for item in d.get("queue", [])
                        )
                    ),
                    "queued prompt retained after resume",
                    timeout=12.0,
                )
                assert_clean()

                # /goal is routed through the Go goal plugin and its sidebar
                # panel renders the goal state.
                client.keys(sid, text="/goal ship the tui")
                client.keys(sid, keys=["enter"])
                wait_state(
                    lambda d: (
                        (d.get("goal") or {}).get("objective") == "ship the tui"
                        and (d.get("goal") or {}).get("status") == "active"
                    ),
                    "goal set through plugin",
                )
                goal_tabs = client.wait(sid, text="Goal 3")
                col, row = token_position(goal_tabs["text"], "Goal")
                client.mouse(sid, "click", col + 1, row + 1)
                client.wait(sid, text="ship the tui")
                assert_contains(client.screen(sid)["text"], "Tokens 0/2000000")
                assert_clean()
                client.keys(sid, keys=["alt+1"])
                client.wait(sid, text="Message the agent")
                client.keys(sid, text="/goal clear")
                client.keys(sid, keys=["enter"])
                wait_state(lambda d: not d.get("goal"), "goal cleared through plugin")
                client.wait(sid, absent="Goal 3")
                assert_clean()
                client.screenshot(sid, "real-daemon-tui-interactions")
            finally:
                client.close(sid)
    finally:
        for pid in daemon_pids:
            try:
                os.kill(pid, signal.SIGTERM)
            except Exception:
                pass
        shutil.rmtree(state_dir, ignore_errors=True)
        shutil.rmtree(workspace, ignore_errors=True)


@test("context window, currency spend, word wrap and kitty image preview")
def _():
    with TuiMcp() as client:
        session = client.open(
            "showcase",
            cols=140,
            rows=40,
            env={"REPLEN_TUI_GRAPHICS": "kitty", "REPLEN_REDUCED_MOTION": "1"},
        )
        try:
            text = client.screen(session)["text"]
            assert_contains(text, "ctx 53.8k/1.0M (5%)")
            assert_contains(text, "$0.0123")
            client.keys(session, keys=["alt+5"])
            hub = client.wait(session, text="Agent Hub")
            assert_contains(hub["text"], "cost $0.03")
            assert_contains(hub["text"], "ctx 12.4k/1.0M (1%)")
            assert_contains(hub["text"], "cost $0.01")
            client.screenshot(session, "agent-hub-context-cost")
        finally:
            client.close(session)

        session = client.open(
            "empty",
            cols=60,
            rows=24,
            env={"REPLEN_REDUCED_MOTION": "1"},
        )
        try:
            words = [
                "alpha",
                "bravo",
                "charlie",
                "delta",
                "echo",
                "foxtrot",
                "golf",
                "hotel",
                "india",
                "juliet",
                "kilo",
                "lima",
            ]
            client.keys(session, text=" ".join(words))
            wrapped = client.wait(session, text="lima")
            rows = wrapped["text"].splitlines()
            top = max(i for i, line in enumerate(rows) if "┌" in line)
            composer_rows = []
            for line in rows[top + 1 :]:
                if "└" in line:
                    break
                composer_rows.append(line)
                if len(composer_rows) > 8:
                    break
            assert_true(
                len(composer_rows) >= 2,
                f"narrow composer must wrap drafts: {composer_rows}",
            )
            for word in words:
                assert_true(
                    any(word in line for line in composer_rows),
                    f"word {word!r} split across wrapped rows: {composer_rows}",
                )
            client.screenshot(session, "composer-word-wrap")
        finally:
            client.close(session)

        session = client.open(
            "empty",
            cols=100,
            rows=32,
            env={"REPLEN_TUI_GRAPHICS": "kitty", "REPLEN_REDUCED_MOTION": "1"},
        )
        try:
            attachment_id = "0123456789abcdef" * 4
            png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/p9sAAAAASUVORK5CYII="
            client.fixture(
                session,
                "patch_state",
                patch={
                    "attachments": {
                        attachment_id: {
                            "id": attachment_id,
                            "name": "shot.png",
                            "mime": "image/png",
                            "data": png,
                        }
                    }
                },
            )
            client.keys(session, text=f"@attachment:{attachment_id} (shot.png) ")
            preview = client.wait(session, text="image: shot.png")
            rows = preview["text"].splitlines()
            top = max(i for i, line in enumerate(rows) if "┌" in line)
            label_row = next(
                i for i, line in enumerate(rows) if "image: shot.png" in line
            )
            bottom = next(i for i in range(label_row + 1, len(rows)) if "└" in rows[i])
            assert_true(
                top < label_row < bottom,
                f"image preview must render inside the composer box: {rows[top : bottom + 1]}",
            )
            assert_true(
                "shot.png" in rows[label_row],
                "attachment preview label missing inside composer",
            )
            client.screenshot(session, "kitty-image-inside-composer")
        finally:
            client.close(session)


print()
print(f"{passed} passed, {len(failures)} failed")
if failures:
    for name, message in failures:
        print(f"\n--- {name} ---\n{message}")
    sys.exit(1)
