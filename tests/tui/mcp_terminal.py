#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""T-13 terminal view state/screenshot checks through the headless TUI MCP."""

from __future__ import annotations

import os
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))

from mcp_client import McpError, TuiMcp  # noqa: E402

ARTIFACTS = HERE / "artifacts" / "mcp-terminal"
ARTIFACTS.mkdir(parents=True, exist_ok=True)


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def main() -> int:
    with TuiMcp() as client:
        session = client.open(
            scenario="terminal",
            cols=120,
            rows=48,
            wait_text="Terminal workspace",
        )
        try:
            client.wait(session, text="Terminal workspace", timeout_ms=4000)
            client.keys(session, keys=["alt+2"])
            client.wait(
                session,
                text="main \u00b7 idle \u00b7 2 unread",
                timeout_ms=4000,
            )
            screen = client.screen(session)
            text = screen["text"]
            require(
                "LLM-created terminals as separate tabs" not in text,
                f"descriptive subtitle should be removed:\n{text}",
            )
            for marker in (
                "[main]",
                "primary python",
                "worker \u00b7 running",
                "build \u00b7 exited",
                "retired \u00b7 terminated",
                "+ new",
                "REPL-Tools: automata.terminal.run, automata.fs.edit",
                "REPLAY & JOURNAL",
                "main-run-1",
                "generation",
                "re-execution can diverge",
                "terminal 1/4",
                "Edited note.py",
            ):
                require(marker in text, f"missing {marker!r} in terminal view:\n{text}")
            require("REPL cell" not in text, f"legacy REPL cell card rendered:\n{text}")
            require(
                "legacy cell must not render" not in text,
                f"legacy transcript cell rendered:\n{text}",
            )
            require("Terminals" in text, f"terminal switcher missing:\n{text}")
            client.screenshot(session, "terminal-view", str(ARTIFACTS))
            client.keys(session, keys=["down"])
            worker = client.wait(session, text="terminal 2/4", timeout_ms=4000)
            for marker in (
                "[worker]",
                "worker build",
                "live line",
                "REPL-Tools: automata.terminal.run, automata.knowledge.search",
            ):
                require(
                    marker in worker["text"],
                    f"missing {marker!r} in worker view:\n{worker['text']}",
                )
            client.screenshot(session, "terminal-rework-owner", str(ARTIFACTS))
            client.resize(session, 80, 24)
            narrow = client.screen(session)["text"]
            require("terminal too small" not in narrow, f"80x24 too small:\n{narrow}")
            client.resize(session, 60, 16)
            compact = client.screen(session)["text"]
            require("terminal too small" not in compact, f"60x16 too small:\n{compact}")
            client.resize(session, 40, 10)
            client.wait(session, text="terminal too small", timeout_ms=4000)
            client.resize(session, 120, 48)
            client.keys(session, keys=["f1"])
            client.wait(session, text="Keyboard shortcuts", timeout_ms=4000)
            client.keys(session, keys=["esc"])
            client.wait(session, absent="Keyboard shortcuts", timeout_ms=4000)
        finally:
            client.close(session)

        themed = client.open(
            scenario="terminal",
            cols=120,
            rows=48,
            theme="ayu-light",
            wait_text="Terminal workspace",
        )
        try:
            client.keys(themed, keys=["alt+2"])
            client.wait(themed, text="REPLAY & JOURNAL", timeout_ms=4000)
            text = client.screen(themed)["text"]
            require("Terminals" in text and "main-run-1" in text, text)
            client.screenshot(themed, "terminal-rework-ayu-light", str(ARTIFACTS))
        finally:
            client.close(themed)

        observer = client.open(
            scenario="terminal_observer",
            cols=120,
            rows=48,
            wait_text="OBSERVER",
        )
        try:
            client.wait(observer, text="OBSERVER", timeout_ms=4000)
            screen = client.screen(observer)
            text = screen["text"]
            require("OBSERVER" in text and "READ-ONLY" in text, text)
            require(
                "Message the agent" not in text, f"observer composer present:\n{text}"
            )
            client.keys(observer, keys=["alt+2"])
            client.wait(observer, text="fork disabled", timeout_ms=4000)
            observer_repl = client.screen(observer)["text"]
            require("fork branches session" not in observer_repl, observer_repl)
            require("fork disabled" in observer_repl, observer_repl)
            require("REPL-Tools: automata.terminal.run" in observer_repl, observer_repl)
            require("Terminals" in observer_repl, observer_repl)
            client.resize(observer, 80, 24)
            narrow = client.screen(observer)["text"]
            require("terminal too small" not in narrow, narrow)
            client.resize(observer, 120, 48)
            client.screenshot(observer, "terminal-observer", str(ARTIFACTS))
        finally:
            client.close(observer)
    print("tui mcp terminal: 3 scenarios passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
