#!/usr/bin/env python3
"""Protocol-aware MCP tests driving the real replen-tui binary directly."""

import json
import os
import sys
import traceback
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))

from mcp_client import McpError, TuiMcp  # noqa: E402

ARTIFACTS = HERE / "artifacts" / "mcp" / "complete"
ARTIFACTS.mkdir(parents=True, exist_ok=True)

passed = 0
failures = []


def test(name):
    def decorator(fn):
        global passed
        try:
            fn()
            passed += 1
            print(f"ok {passed} - {name}")
        except Exception as error:  # noqa: BLE001
            failures.append((name, traceback.format_exc()))
            print(f"not ok - {name}: {error}")
        return fn

    return decorator


def assert_true(condition, message="assertion failed"):
    if not condition:
        raise AssertionError(message)


def contains(text, needle, message=None):
    if needle not in text:
        raise AssertionError(message or f"expected {needle!r} in screen:\n{text}")


@test("MCP protocol exposes the complete tool surface and schemas")
def _():
    with TuiMcp() as client:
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
                tool.get("inputSchema", {}).get("type") == "object", tool["name"]
            )


@test("real replen-tui reports negotiated modes, frame metadata and journal")
def _():
    with TuiMcp() as client:
        session = client.open("showcase", cols=120, rows=36)
        try:
            state = client.state(session)
            modes = state["modes"]
            assert_true(state["alternate_screen"] is True, str(state))
            assert_true(modes["bracketed_paste"] is True, str(modes))
            assert_true(modes["focus_events"] is True, str(modes))
            assert_true(modes["mouse_mode"] == "any-motion", str(modes))
            assert_true(modes["mouse_encoding"] == "sgr", str(modes))
            assert_true(state["cursor"]["hidden"] is True, str(state))
            assert_true(state["frame_seq"] >= 1, str(state))
            assert_true(bool(state["frame_hash"]), str(state))
            # Startup probes keyboard enhancement (ignored) and DA1 (answered).
            assert_true(
                state["query_count"] >= 1
                and state["query_count"] == state["reply_count"],
                str(state),
            )
            unhandled = " ".join(state["unhandled"])
            assert_true(
                "?1004" not in unhandled and "?2026" not in unhandled, unhandled
            )

            screen = client.screen(session, cells=True)
            assert_true("title" in screen["screen"], str(screen["screen"].keys()))
            assert_true("modes" in screen["screen"], str(screen["screen"].keys()))
            assert_true(
                "cursor_style" in screen["screen"], str(screen["screen"].keys())
            )

            io = client.tool("tui_io", {"session": session, "limit": 1000})
            kinds = {entry["kind"] for entry in io["entries"]}
            assert_true({"output", "frame"} <= kinds, str(kinds))
            seqs = [entry["seq"] for entry in io["entries"]]
            assert_true(seqs == sorted(seqs) and len(seqs) == len(set(seqs)), str(seqs))
        finally:
            client.close(session)


@test("mode-aware paste, focus and clipboard work on real replen-tui")
def _():
    with TuiMcp() as client:
        session = client.open("showcase", cols=120, rows=36)
        try:
            result = client.tool(
                "tui_keys",
                {
                    "session": session,
                    "paste": "pasted via mode",
                    "settle": "frame",
                },
            )
            sent = result["sent"][0]
            assert_true(sent["bracketed"] is True, str(result))
            assert_true(result["settle"]["mode"] == "frame", str(result))
            client.wait(session, text="pasted via mode")
            state = client.state(session)
            assert_true(state["frame_seq"] >= result["settle"]["frame_seq"], str(state))

            focus = client.tool("tui_focus", {"session": session, "state": "in"})
            assert_true(focus["ok"] and focus["bytes"] == 3, str(focus))
            client.tool("tui_focus", {"session": session, "state": "out"})

            set_result = client.tool(
                "tui_clipboard",
                {
                    "session": session,
                    "op": "set",
                    "text": "clip text",
                },
            )
            assert_true(set_result["clipboard"] == "clip text", str(set_result))
            got = client.tool("tui_clipboard", {"session": session, "op": "get"})
            assert_true(got["clipboard"] == "clip text", str(got))
            cleared = client.tool("tui_clipboard", {"session": session, "op": "clear"})
            assert_true(cleared["clipboard"] is None, str(cleared))

            io = client.tool("tui_io", {"session": session, "limit": 2000})
            inputs = [entry for entry in io["entries"] if entry["kind"] == "input"]
            assert_true(
                any("\\x1b[I" in entry["data"] for entry in inputs), str(inputs[-10:])
            )
            assert_true(
                any("\\x1b[200~" in entry["data"] for entry in inputs),
                str(inputs[-10:]),
            )
        finally:
            client.close(session)


@test("text locator clicks the real top session tab and submits via Send")
def _():
    with TuiMcp() as client:
        session = client.open("showcase", cols=120, rows=36)
        try:
            found = client.tool(
                "tui_find", {"session": session, "text": "Review parser patch"}
            )
            assert_true(found["count"] >= 1, str(found))
            match = found["matches"][0]
            assert_true(
                all(key in match for key in ("row", "col", "x", "y", "width", "style")),
                str(match),
            )
            clicked = client.tool(
                "tui_mouse",
                {
                    "session": session,
                    "action": "click",
                    "text": "Review parser patch",
                    "occurrence": 1,
                    "settle": "frame",
                },
            )
            assert_true(clicked["locator"] is not None, str(clicked))
            assert_true(clicked["encoding"] == "sgr", str(clicked))
            client.wait(session, text="Selected session: Review parser patch")
            assert_true(
                client.actions(session)[-1]
                == {
                    "type": "select_session",
                    "session": "sess_review",
                },
                str(client.actions(session)[-1]),
            )

            client.keys(session, text="locator send")
            client.wait(session, text="locator send▏")
            send = client.tool("tui_find", {"session": session, "regex": r"\[ Send \]"})
            assert_true(send["count"] >= 1, str(send))
            client.tool(
                "tui_mouse",
                {
                    "session": session,
                    "action": "click",
                    "regex": r"\[ Send \]",
                    "settle": "frame",
                },
            )
            client.wait(session, text="Message the agent")
            actions = client.actions(session)
            assert_true(
                any(
                    action.get("type") == "submit"
                    and action.get("text") == "locator send"
                    for action in actions
                ),
                str(actions[-3:]),
            )
        finally:
            client.close(session)


@test("drag, double-click, wheel and wait predicates exercise real TUI")
def _():
    with TuiMcp() as client:
        session = client.open("showcase", cols=120, rows=36)
        try:
            found = client.tool(
                "tui_find", {"session": session, "text": "I patched"}
            )
            assert_true(found["count"] >= 1, str(found))
            match = found["matches"][0]
            drag = client.tool(
                "tui_mouse",
                {
                    "session": session,
                    "action": "drag",
                    "x": match["x"],
                    "y": match["y"],
                    "to_x": match["x"] + 20,
                    "to_y": match["y"],
                    "settle": "frame",
                },
            )
            assert_true(drag["events"] >= 4 and drag["encoding"] == "sgr", str(drag))
            # Drag selects content and copies it; clear the selection/notice so
            # the footer shows the scroll indicator again during the wheel checks.
            client.wait(session, regex=r"Cop(ied|y)", timeout_ms=4000)
            client.keys(session, keys=["esc"])
            client.wait(session, absent="Cop", timeout_ms=4000)
            double = client.tool(
                "tui_mouse",
                {
                    "session": session,
                    "action": "click",
                    "x": 40,
                    "y": 12,
                    "clicks": 2,
                    "button": "middle",
                    "settle": "frame",
                },
            )
            assert_true(double["events"] == 4, str(double))
            before = client.state(session)["frame_seq"]
            wheel = client.tool(
                "tui_mouse",
                {
                    "session": session,
                    "action": "wheel_up",
                    "x": 60,
                    "y": 15,
                    "settle": "frame",
                },
            )
            assert_true(wheel["encoding"] == "sgr", str(wheel))
            assert_true(wheel["settle"]["settled"] is True, str(wheel))
            client.wait(session, frame_gt=before)
            moved = client.screen(session)["text"]
            assert_true("↑3" in moved, moved[:400])
            client.tool(
                "tui_mouse",
                {
                    "session": session,
                    "action": "wheel_down",
                    "x": 60,
                    "y": 15,
                    "settle": "frame",
                },
            )
            client.wait(session, absent="↑3")
            assert_true("↑3" in moved, moved[:400])
            client.wait(
                session,
                mode={
                    "bracketed_paste": True,
                    "focus_events": True,
                    "mouse_mode": "any-motion",
                    "mouse_encoding": "sgr",
                },
            )
            title = client.state(session)["title"]
            client.wait(session, title=title)
            client.wait(session, stable_ms=40)
        finally:
            client.close(session)


@test("drag selection copies Markdown source clipped to the conversation")
def _():
    with TuiMcp() as client:
        session = client.open(
            "showcase",
            cols=120,
            rows=36,
            env={"REPLEN_TUI_CLIPBOARD": "osc52"},
        )
        try:
            first = client.tool("tui_find", {"session": session, "text": "I patched"})
            second = client.tool(
                "tui_find", {"session": session, "text": "regression coverage"}
            )
            assert_true(
                first["count"] >= 1 and second["count"] >= 1, str((first, second))
            )
            start = first["matches"][0]
            end = second["matches"][0]
            drag = client.tool(
                "tui_mouse",
                {
                    "session": session,
                    "action": "drag",
                    "x": start["x"],
                    "y": start["y"],
                    "to_x": end["x"] + end["width"],
                    "to_y": end["y"],
                    "settle": "none",
                },
            )
            assert_true(drag["events"] >= 4, str(drag))
            expected = (
                "I patched `decode.rs` and `stream.rs`, then added regression "
                "coverage for 2/3/4-byte splits."
            )
            client.wait(session, clipboard=expected, timeout_ms=4000)
            client.wait(session, text="Copied", timeout_ms=4000)
            screen = client.screen(session)["text"]
            assert_true("Copied" in screen and "OSC 52" in screen, screen)
            assert_true(
                "│" not in expected and "Conversation" not in expected, expected
            )
        finally:
            client.close(session)


@test("composer drag selection copies and paste replaces the selection")
def _():
    with TuiMcp() as client:
        session = client.open(
            "showcase",
            cols=120,
            rows=36,
            env={"REPLEN_TUI_CLIPBOARD": "osc52"},
        )
        try:
            client.keys(session, text="alpha beta gamma")
            client.wait(session, text="alpha beta gamma", timeout_ms=4000)
            found = client.tool(
                "tui_find", {"session": session, "text": "alpha beta gamma"}
            )
            assert_true(found["count"] == 1, str(found))
            match = found["matches"][0]
            x, y = match["x"], match["y"]
            drag = client.tool(
                "tui_mouse",
                {
                    "session": session,
                    "action": "drag",
                    "x": x + 6,
                    "y": y,
                    "to_x": x + 16,
                    "to_y": y,
                    "settle": "frame",
                },
            )
            assert_true(drag["events"] >= 4 and drag["encoding"] == "sgr", str(drag))
            client.wait(session, clipboard="beta gamma", timeout_ms=4000)
            client.wait(session, text="Copied 10 chars", timeout_ms=4000)
            client.tool("tui_clipboard", {"session": session, "op": "clear"})
            client.keys(session, keys=["ctrl+shift+c"])
            client.wait(session, clipboard="beta gamma", timeout_ms=4000)
            client.keys(session, paste="B")
            client.wait(session, text="alpha B", timeout_ms=4000)
            screen = client.screen(session)["text"]
            assert_true("alpha B" in screen and "gamma" not in screen, screen)
        finally:
            client.close(session)


@test("frame timeline captures animation, full frames and screenshots")
def _():
    with TuiMcp() as client:
        session = client.open("showcase", cols=120, rows=36)
        try:
            started = client.tool(
                "tui_keys",
                {
                    "session": session,
                    "text": "animate",
                    "settle": "frame",
                },
            )
            assert_true(
                started["settle"]["mode"] == "frame"
                and started["settle"]["settled"] is True,
                str(started),
            )
            waited = client.wait(session, text="animate")
            first_seq = waited["frame_seq"]
            assert_true(first_seq >= 1, str(waited))
            timeline = client.tool(
                "tui_frames", {"session": session, "since": 0, "limit": 256}
            )
            assert_true(timeline["count"] >= 1, str(timeline))
            seqs = [frame["seq"] for frame in timeline["frames"]]
            assert_true(seqs == sorted(seqs), str(seqs))
            latest = timeline["latest_seq"]
            assert_true(latest >= first_seq, str(timeline))

            # The caret blinks while a draft exists, committing another frame.
            client.wait(session, frame_gt=latest, timeout_ms=2500)
            blink_seq = client.state(session)["frame_seq"]
            assert_true(blink_seq > latest, str(blink_seq))
            full = client.tool("tui_frames", {"session": session, "seq": first_seq})
            assert_true(full["ok"] and full["frame"]["seq"] == first_seq, str(full))
            assert_true(
                "animate" in full["frame"]["text"], str(full["frame"]["text"])[:400]
            )

            shot = client.tool(
                "tui_screenshot",
                {
                    "session": session,
                    "name": "timeline-frame",
                    "dir": str(ARTIFACTS),
                    "frame": first_seq,
                },
            )
            artifact = shot["artifacts"]
            for key in ("text", "ansi", "json", "svg", "png"):
                path = Path(artifact[key])
                assert_true(
                    path.is_file() and path.stat().st_size > 0, f"missing {path}"
                )
            assert_true(
                "animate" in Path(artifact["text"]).read_text(), artifact["text"]
            )
        finally:
            client.close(session)


PROBE = r"""
import os, select, sys, termios, tty, time
fd = sys.stdin.fileno()
old = termios.tcgetattr(fd)
tty.setraw(fd)
out = sys.stdout.buffer
out.write(b"\x1b[?1h\x1b[?1003h\x1b[?1006h\x1b[?1004h\x1b[?2004h\x1b[>3u")
out.write(b"\x1b]2;Probe App\x07")
out.write(b"\x1b]52;c;cHJvYmVjbGlw\x07")
out.write(b"\x07\x1b]8;;https://example.test/probe\x07")
out.write(b"\x1b[c\x1b[6n\x1b[?1004$p\x1b]11;?\x1b\\\x1b]52;c;?\x1b\\")
out.flush()
replies = b""
deadline = time.monotonic() + 1.2
while time.monotonic() < deadline:
    ready, _, _ = select.select([fd], [], [], 0.05)
    if ready:
        chunk = os.read(fd, 4096)
        if not chunk:
            break
        replies += chunk
        out.write(b"\r\nREPLY " + chunk.hex().encode() + b"\r\n")
        out.flush()
out.write(b"\r\nSENT " + replies.hex().encode() + b"\r\n")
out.flush()
try:
    while True:
        chunk = os.read(fd, 4096)
        if not chunk or b"q" in chunk:
            break
        out.write(b"\r\nGOT " + chunk.hex().encode() + b"\r\n")
        out.flush()
finally:
    termios.tcsetattr(fd, termios.TCSADRAIN, old)
"""


@test("protocol probe receives query replies and negotiated key encodings")
def _():
    probe_path = Path("/tmp/opencode") / f"tui-mcp-probe-{os.getpid()}.py"
    probe_path.write_text(PROBE)
    try:
        with TuiMcp() as client:
            session = client.open(
                None,
                cols=100,
                rows=30,
                wait_text="SENT",
                program="/usr/bin/python3",
                args=[str(probe_path)],
            )
            try:
                state = client.state(session)
                modes = state["modes"]
                assert_true(modes["application_cursor"] is True, str(modes))
                assert_true(modes["bracketed_paste"] is True, str(modes))
                assert_true(modes["focus_events"] is True, str(modes))
                assert_true(modes["mouse_mode"] == "any-motion", str(modes))
                assert_true(modes["mouse_encoding"] == "sgr", str(modes))
                assert_true(modes["kitty_keyboard_flags"] == 3, str(modes))
                assert_true(state["title"] == "Probe App", str(state))
                assert_true(state["clipboard"] == "probeclip", str(state))
                assert_true(state["bells"] >= 1, str(state))
                assert_true("https://example.test/probe" in state["links"], str(state))
                assert_true(state["query_count"] >= 5, str(state))
                assert_true(state["reply_count"] >= 5, str(state))

                replies = client.tool(
                    "tui_io",
                    {
                        "session": session,
                        "kind": "reply",
                        "limit": 50,
                    },
                )
                labels = {entry["label"] for entry in replies["entries"]}
                assert_true(
                    {"DA1", "DSR-cursor", "DECRQM-1004", "OSC-11-colour", "OSC-52-read"}
                    <= labels,
                    str(labels),
                )
                text = client.screen(session)["text"]
                assert_true("REPLY" in text, text[:800])
                assert_true("1b5b3f36323b323263" in text, text[:800])  # DA1
                assert_true("1b5b3f313030343b312479" in text, text[:800])  # DECRQM set
                import base64

                clip_hex = (b"\x1b]52;c;" + base64.b64encode(b"probeclip")).hex()
                assert_true(clip_hex in text, f"{clip_hex} not in {text[:1200]}")

                client.tool(
                    "tui_keys", {"session": session, "keys": ["up"], "settle": "frame"}
                )
                client.wait(session, text="GOT 1b4f41")
                client.tool(
                    "tui_keys",
                    {"session": session, "key": "a", "action": "up", "settle": "frame"},
                )
                client.wait(session, text="GOT 1b5b39373b313a3375")
                client.tool(
                    "tui_keys",
                    {
                        "session": session,
                        "key": "shift+a",
                        "action": "press",
                        "settle": "frame",
                    },
                )
                client.wait(session, text="GOT 1b5b36353b323a3175")
            finally:
                client.close(session)
    finally:
        if probe_path.exists():
            probe_path.unlink()


print(f"\n{passed} passed, {len(failures)} failed")
if failures:
    for name, detail in failures:
        print(f"\n--- {name} ---\n{detail}")
    sys.exit(1)
