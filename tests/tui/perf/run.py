#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Deterministic long-session perf probe for automata-tui.

Starts a mock loopback backend serving a windowed transcript, drives the
interactive TUI under a pty while appending blocks, and reports the render
time distribution from the TUI profile log.

Usage:
    python3 tests/tui/perf/run.py [--bin PATH] [--initial 60] [--append 150]
"""

from __future__ import annotations

import argparse
import fcntl
import json
import os
import pty
import select
import signal
import struct
import subprocess
import tempfile
import termios
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def base_snapshot() -> dict:
    return {
        "epoch": 1,
        "revision": 1,
        "status": "streaming",
        "style": "ayu-slate",
        "theme": "ayu-slate",
        "session": {
            "id": "sess_perf",
            "title": "perf",
            "branch": "main",
            "model": "mock-model",
            "provider": "mock",
            "agent": "implementer",
            "status": "streaming",
            "effort": None,
        },
        "sessions": [
            {
                "id": "sess_perf",
                "title": "perf",
                "status": "streaming",
                "cells": 0,
                "active": True,
            }
        ],
        "open_sessions": [
            {
                "id": "sess_perf",
                "title": "perf",
                "status": "streaming",
                "cells": 0,
                "active": True,
            }
        ],
        "workspace": {"name": "perf", "path": "/tmp/opencode/perf-ws"},
        "transcript": [],
        "transcript_windowed": True,
        "transcript_start": 0,
        "transcript_total": 0,
        "terminals": [
            {
                "id": "main",
                "state": "idle",
                "unread": 0,
                "purpose": "main",
                "events": [],
            }
        ],
        "context": {"used": 1000, "window": 1000000, "percent": 1, "rounds": []},
        "repl": {"count": 0, "annotations": []},
        "instructions": [],
        "symbols": [],
        "subagents": [],
        "models": [],
        "agents": [],
        "provider": {"name": "mock", "auth": "present", "status": "ready"},
        "plugins": [],
        "run": {"model": "mock-model", "turns": 0, "events": []},
        "effort": {
            "level": "medium",
            "model": "mock-model",
            "offered": ["low", "medium"],
        },
    }


def say_block(index: int) -> dict:
    prose = (
        "Some prose paragraph with **bold** and `inline` code and a little more text to wrap. "
        * 12
    )
    code = f"fn compute_{index}(x: usize) -> usize {{ x * 2 + 1 }}\n" * 8
    text = f"## Answer {index}\n\n{prose}\n\n```rust\n{code}```\n"
    return {
        "type": "say",
        "id": f"say-{index}",
        "say_kind": "markdown",
        "title": "",
        "text": text,
    }


class PerfState:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.snapshot = base_snapshot()
        self.revision = 1
        self.stop = False
        self.blocks: list[dict] = []


def snapshot_for(blocks: list[dict], revision: int) -> dict:
    snapshot = base_snapshot()
    snapshot["transcript"] = blocks[-40:]
    snapshot["transcript_start"] = max(0, len(blocks) - 40)
    snapshot["transcript_total"] = len(blocks)
    snapshot["revision"] = revision
    return snapshot


class Handler(BaseHTTPRequestHandler):
    state: PerfState

    def log_message(self, *args) -> None:
        pass

    def do_GET(self) -> None:
        state = self.server.state
        if self.path.startswith("/api/health"):
            body = json.dumps(
                {
                    "ok": True,
                    "service": "automata-web",
                    "actions": ["close_session_tab"],
                    "epoch": 1,
                    "revision": state.revision,
                    "daemon": {
                        "pid": self.server.server_port,
                        "workspace": "/tmp/opencode/perf-ws",
                        "version": "0.1.0",
                        "build": "0.1.0",
                        "api": "1.0",
                        "protocol": "1.1",
                        "busy": False,
                        "multi_workspace": False,
                    },
                }
            ).encode()
        elif self.path.startswith("/api/tui/state") or self.path.startswith(
            "/api/state"
        ):
            with state.lock:
                body = json.dumps(state.snapshot).encode()
        elif self.path.startswith("/api/tui/events"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            try:
                last = -1
                while not state.stop:
                    time.sleep(0.02)
                    with state.lock:
                        revision = state.revision
                    if revision != last:
                        last = revision
                        self.wfile.write(
                            f'data: {{"epoch":1,"revision":{revision}}}\n\n'.encode()
                        )
                        self.wfile.flush()
            except (BrokenPipeError, ConnectionResetError, OSError):
                return
            return
        elif self.path.startswith("/api/tui/context"):
            body = b'{"rounds":[]}'
        elif self.path.startswith("/api/tui/transcript"):
            from urllib.parse import parse_qs, urlsplit

            query = parse_qs(urlsplit(self.path).query)
            before = int(query.get("before", [len(state.blocks)])[0])
            limit = int(query.get("limit", [40])[0])
            with state.lock:
                blocks = state.blocks
                total = len(blocks)
            end = max(0, min(before, total))
            start = max(0, end - limit)
            body = json.dumps(
                {
                    "session": "sess_perf",
                    "start": start,
                    "end": end,
                    "total": total,
                    "blocks": blocks[start:end],
                }
            ).encode()
        else:
            body = b"{}"
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self) -> None:
        length = int(self.headers.get("Content-Length", 0))
        self.rfile.read(length)
        with self.server.state.lock:
            body = json.dumps(self.server.state.snapshot).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def run(
    binary: str,
    initial: int,
    append: int,
    total: int | None = None,
    scroll_pages: int = 0,
) -> int:
    state = PerfState()
    start_count = total if total is not None else initial
    blocks = [{"type": "user", "id": "u0", "text": "start"}] + [
        say_block(i) for i in range(start_count)
    ]
    state.blocks = blocks
    state.snapshot = snapshot_for(blocks, 1)
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.state = state
    port = server.server_address[1]
    threading.Thread(target=server.serve_forever, daemon=True).start()
    profile = os.path.join(tempfile.mkdtemp(prefix="automata-tui-perf-"), "profile.log")
    env = dict(os.environ)
    env.update(
        {
            "AUTOMATA_BACKEND": f"http://127.0.0.1:{port}",
            "AUTOMATA_TUI_PROFILE_LOG": profile,
            "AUTOMATA_TUI_PROFILE_ALL": "1",
            "AUTOMATA_TUI_STALL_MS": "1",
            "TERM": "xterm-256color",
            "NO_COLOR": "1",
        }
    )
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 36, 120, 0, 0))
    process = subprocess.Popen(
        [binary, "--width", "120", "--height", "36"],
        stdin=slave,
        stdout=slave,
        stderr=slave,
        env=env,
        close_fds=True,
    )
    os.close(slave)

    def drain() -> None:
        while process.poll() is None:
            try:
                ready, _, _ = select.select([master], [], [], 0.2)
                if ready:
                    os.read(master, 65536)
            except OSError:
                break

    threading.Thread(target=drain, daemon=True).start()
    # The binary probes the terminal once before its first frame; wait for that
    # frame instead of guessing a startup delay.
    deadline = time.time() + 10
    while time.time() < deadline and process.poll() is None:
        if os.path.exists(profile) and os.path.getsize(profile) > 0:
            break
        time.sleep(0.05)
    time.sleep(0.2)
    for index in range(append):
        time.sleep(0.04)
        blocks.append(say_block(1000 + index))
        with state.lock:
            state.revision += 1
            state.snapshot = snapshot_for(blocks, state.revision)
    if scroll_pages > 0:
        # Jump to the top of the loaded window so older pages are fetched and
        # prepended; each prepend renders in the TUI profile log.
        for _ in range(scroll_pages):
            os.write(master, b"\x1b[H")
            time.sleep(0.12)
    time.sleep(0.4)
    try:
        process.send_signal(signal.SIGTERM)
        process.wait(timeout=3)
    except subprocess.TimeoutExpired:
        process.kill()
    try:
        os.close(master)
    except OSError:
        pass
    state.stop = True
    server.shutdown()
    lines: list[str] = []
    if os.path.exists(profile):
        with open(profile, encoding="utf-8") as handle:
            lines = handle.read().splitlines()
    renders = []
    transcripts = []
    loaded_blocks = []
    for line in lines:
        parts = dict(part.split("=", 1) for part in line.split() if "=" in part)
        try:
            renders.append(float(parts.get("render_ms", "0")))
            if "transcript" in parts:
                transcripts.append(int(parts["transcript"]))
            if "loaded" in parts:
                loaded_blocks.append(int(parts["loaded"]))
        except ValueError:
            pass
    renders.sort()
    if not renders:
        print("no frames recorded")
        return 1
    p50 = renders[len(renders) // 2]
    p95 = renders[min(len(renders) - 1, int(len(renders) * 0.95))]
    print(
        f"frames={len(renders)} over_5ms={sum(1 for value in renders if value > 5)} "
        f"p50={p50:.2f}ms p95={p95:.2f}ms max={renders[-1]:.1f}ms "
        f"transcript_total_max={max(transcripts) if transcripts else 0} "
        f"loaded_max={max(loaded_blocks) if loaded_blocks else 0}"
    )
    return 0


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--bin", default=os.path.expanduser("~/.local/bin/automata-tui")
    )
    parser.add_argument("--initial", type=int, default=60)
    parser.add_argument("--append", type=int, default=150)
    parser.add_argument(
        "--total",
        type=int,
        default=None,
        help="total transcript blocks in the fixture (default: --initial)",
    )
    parser.add_argument(
        "--scroll-pages",
        type=int,
        default=0,
        help="send this many PageUp keys after appending (measures page prepend)",
    )
    args = parser.parse_args()
    return run(args.bin, args.initial, args.append, args.total, args.scroll_pages)


if __name__ == "__main__":
    raise SystemExit(main())
