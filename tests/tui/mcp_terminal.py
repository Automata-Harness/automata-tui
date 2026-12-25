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
            wait_text="[main]",
        )
        try:
            client.wait(session, text="[main]", timeout_ms=4000)
            screen = client.screen(session)
            text = screen["text"]
            for marker in (
                "[main]",
                "primary python",
                "[worker]",
                "worker build",
                "running",
                "[build]",
                "exited",
                "[retired]",
                "terminated",
                "diff note.py",
                "+new",
                "unknown event fallback",
            ):
                require(marker in text, f"missing {marker!r} in terminal view:\n{text}")
            require("REPL cell" not in text, f"legacy REPL cell card rendered:\n{text}")
            require(
                "legacy cell must not render" not in text,
                f"legacy transcript cell rendered:\n{text}",
            )
            client.screenshot(session, "terminal-view", str(ARTIFACTS))
        finally:
            client.close(session)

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
            require("Message the agent" not in text, f"observer composer present:\n{text}")
            require("REPL cell" not in text, text)
            client.screenshot(observer, "terminal-observer", str(ARTIFACTS))
        finally:
            client.close(observer)
    print("tui mcp terminal: 2 scenarios passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
