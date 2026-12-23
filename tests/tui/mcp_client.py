"""Small stdio MCP client for the headless Automata TUI test harness."""

import json
import os
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TARGET = Path(os.environ.get("AUTOMATA_TARGET_DIR") or (ROOT / "target"))
DEFAULT_BINARY = TARGET / "debug" / "automata-tui-mcp"


class McpError(RuntimeError):
    pass


class TuiMcp:
    def __init__(self, binary=None, env=None):
        binary = str(binary or os.environ.get("AUTOMATA_TUI_MCP_BIN", DEFAULT_BINARY))
        child_env = dict(os.environ)
        if env:
            child_env.update(env)
        self.proc = subprocess.Popen(
            [binary],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
            env=child_env,
        )
        self.next_id = 1
        init = self.request(
            "initialize",
            {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "automata-tui-mcp-tests", "version": "1.0"},
            },
        )
        if "result" not in init:
            raise McpError(f"initialize failed: {init}")
        self.server_info = init["result"].get("serverInfo", {})
        self.notify("notifications/initialized")

    def notify(self, method, params=None):
        self._write({"jsonrpc": "2.0", "method": method, "params": params or {}})

    def _write(self, value):
        assert self.proc.stdin is not None
        self.proc.stdin.write(json.dumps(value) + "\n")
        self.proc.stdin.flush()

    def request(self, method, params=None, timeout=30.0):
        request_id = self.next_id
        self.next_id += 1
        self._write(
            {
                "jsonrpc": "2.0",
                "id": request_id,
                "method": method,
                "params": params or {},
            }
        )
        assert self.proc.stdout is not None
        deadline = time.time() + timeout
        while time.time() < deadline:
            line = self.proc.stdout.readline()
            if not line:
                error = ""
                if self.proc.stderr is not None:
                    try:
                        error = self.proc.stderr.read()
                    except Exception:
                        error = ""
                raise McpError(f"MCP server closed stdout: {error}")
            try:
                message = json.loads(line)
            except json.JSONDecodeError:
                continue
            if message.get("id") == request_id:
                return message
        raise McpError(f"timeout waiting for MCP response to {method}")

    def tool(self, name, arguments=None):
        response = self.request(
            "tools/call", {"name": name, "arguments": arguments or {}}
        )
        if "error" in response:
            raise McpError(f"{name}: {response['error']}")
        result = response.get("result", {})
        if result.get("isError"):
            content = result.get("content", [])
            message = content[0].get("text", "") if content else str(result)
            raise McpError(f"{name}: {message}")
        content = result.get("content", [])
        if content and content[0].get("type") == "text":
            try:
                return json.loads(content[0]["text"])
            except json.JSONDecodeError:
                return content[0]["text"]
        return result

    def list_tools(self):
        response = self.request("tools/list")
        if "error" in response:
            raise McpError(str(response["error"]))
        return response["result"]["tools"]

    def open(
        self,
        scenario=None,
        cols=120,
        rows=36,
        wait_text="automata / harness",
        timeout_ms=5000,
        **params,
    ):
        arguments = {"cols": cols, "rows": rows, **params}
        if scenario is not None:
            arguments["fixture"] = scenario
        opened = self.tool("tui_open", arguments)
        session = opened["session_id"]
        if wait_text:
            try:
                self.wait(session, text=wait_text, timeout_ms=timeout_ms)
            except McpError:
                self.close(session)
                raise
        return session

    def close(self, session):
        return self.tool("tui_close", {"session": session})

    def keys(self, session, keys=None, text=None, paste=None, raw=None, bracketed=True):
        args = {"session": session}
        if keys is not None:
            args["keys"] = keys
        if text is not None:
            args["text"] = text
        if paste is not None:
            args["paste"] = paste
        if raw is not None:
            args["raw"] = raw
        if not bracketed:
            args["bracketed"] = False
        return self.tool("tui_keys", args)

    def mouse(self, session, action, x, y, **args):
        return self.tool(
            "tui_mouse", {"session": session, "action": action, "x": x, "y": y, **args}
        )

    def resize(self, session, cols, rows):
        return self.tool("tui_resize", {"session": session, "cols": cols, "rows": rows})

    def signal(self, session, signal):
        return self.tool("tui_signal", {"session": session, "signal": signal})

    def wait(self, session, timeout_ms=4000, **condition):
        args = {"session": session, "timeout_ms": timeout_ms, **condition}
        return self.tool("tui_wait", args)

    def screen(self, session, cells=False):
        return self.tool("tui_screen", {"session": session, "cells": cells})

    def screenshot(self, session, name, directory=None):
        args = {"session": session, "name": name}
        if directory:
            args["dir"] = str(directory)
        return self.tool("tui_screenshot", args)

    def state(self, session):
        return self.tool("tui_state", {"session": session})["state"]

    def fixture(self, session, op, **params):
        return self.tool("tui_fixture", {"session": session, "op": op, **params})

    def actions(self, session):
        return self.fixture(session, "actions")["actions"]

    def trace(self, session):
        return self.tool("tui_trace", {"session": session})["trace"]

    def replay(self, session, steps):
        return self.tool("tui_replay", {"session": session, "steps": steps})

    def diff(self, session, before):
        return self.tool("tui_diff", {"session": session, "before": before})["diff"]

    def terminate(self):
        try:
            if self.proc.stdin and not self.proc.stdin.closed:
                self.proc.stdin.close()
        except Exception:
            pass
        try:
            self.proc.wait(timeout=3)
        except Exception:
            self.proc.kill()
            self.proc.wait(timeout=3)

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        self.terminate()
