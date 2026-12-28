#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Daemon-side probe for the lean TUI snapshot at long-session scale.

Builds a workspace whose active session has roughly --blocks transcript
blocks by running the mock provider (no network or provider spend), starts
automatad against it, selects the session, then reports /api/tui/state bytes,
latency and the largest fields.

Usage:
    python3 tests/tui/perf/daemon_probe.py --blocks 1000
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import statistics
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path


def run_turns(
    automata: str, workspace: Path, home: Path, python_path: str, turns: int
) -> str:
    session_id = ""
    env = dict(os.environ)
    env["AUTOMATA_HOME"] = str(home)
    env["AUTOMATA_PYTHON_PATH"] = python_path
    for index in range(turns):
        done = subprocess.run(
            [
                automata,
                "run",
                f"probe pass {index}",
                "--provider",
                "mock",
                "--root",
                str(workspace),
                "--session",
                "probe",
                "--turns",
                "12",
                "--output",
                "json",
            ],
            env=env,
            capture_output=True,
            text=True,
            timeout=120,
            check=False,
        )
        if done.returncode not in (0, 1):
            raise SystemExit(
                f"automata run failed at pass {index}: {done.stderr[-400:]}"
            )
        if not session_id:
            try:
                session_id = json.loads(done.stdout)["session_id"]
            except (ValueError, KeyError):
                pass
    sessions = workspace / ".automata" / "sessions"
    if session_id and (sessions / "probe").is_dir():
        os.replace(sessions / "probe", sessions / session_id)
    return session_id


def measure(
    automatad: str,
    workspace: Path,
    state_dir: Path,
    home: Path,
    python_path: str,
    session_id: str,
) -> None:
    env = dict(os.environ)
    env["AUTOMATA_HOME"] = str(home)
    env["AUTOMATA_PYTHON_PATH"] = python_path
    env["AUTOMATA_STATE_DIR"] = str(state_dir)
    port = 38451
    log = state_dir / "daemon.log"
    with log.open("w", encoding="utf-8") as handle:
        proc = subprocess.Popen(
            [
                automatad,
                "serve",
                "--root",
                str(workspace),
                "--socket",
                str(state_dir / "run" / "a.sock"),
                "--web-port",
                str(port),
            ],
            env=env,
            stdout=handle,
            stderr=subprocess.STDOUT,
        )
        try:
            for _ in range(150):
                try:
                    urllib.request.urlopen(
                        f"http://127.0.0.1:{port}/api/health", timeout=1
                    )
                    break
                except (urllib.error.URLError, OSError):
                    time.sleep(0.2)
            else:
                raise SystemExit(
                    "daemon did not become healthy: " + log.read_text()[-600:]
                )
            request = urllib.request.Request(
                f"http://127.0.0.1:{port}/api/action",
                data=json.dumps(
                    {"type": "select_session", "session": session_id}
                ).encode(),
                headers={"Content-Type": "application/json", "X-Automata-UI": "1"},
            )
            urllib.request.urlopen(request, timeout=60).read()
            last = -1
            raw = b""
            for _ in range(200):
                raw = urllib.request.urlopen(
                    f"http://127.0.0.1:{port}/api/tui/state", timeout=60
                ).read()
                if len(raw) == last:
                    break
                last = len(raw)
                time.sleep(0.1)
            latencies = []
            for _ in range(8):
                started = time.perf_counter()
                raw = urllib.request.urlopen(
                    f"http://127.0.0.1:{port}/api/tui/state", timeout=60
                ).read()
                latencies.append((time.perf_counter() - started) * 1000)
            snapshot = json.loads(raw)
            parts = sorted(
                ((len(json.dumps(value)), key) for key, value in snapshot.items()),
                reverse=True,
            )[:8]
            print(
                f"bytes={len(raw)} median_ms={statistics.median(latencies):.1f} "
                f"min_ms={min(latencies):.1f} transcript_total={snapshot.get('transcript_total')} "
                f"window={len(snapshot.get('transcript', []))}"
            )
            print("fields: " + ", ".join(f"{key}={size}" for size, key in parts))
            terminals = snapshot.get("terminals", [])
            print(
                "terminals: "
                + ", ".join(
                    f"{t.get('id')}:events={len(t.get('events', []))}"
                    for t in terminals
                )
            )
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--blocks", type=int, default=1000)
    parser.add_argument(
        "--automata", default=os.path.expanduser("~/.local/bin/automata")
    )
    parser.add_argument(
        "--automatad", default=os.path.expanduser("~/.local/bin/automatad")
    )
    parser.add_argument(
        "--python-path",
        default=os.path.expanduser("~/.local/state/automata/runtime/python"),
    )
    args = parser.parse_args()
    base = Path(tempfile.mkdtemp(prefix="automata-perf-daemon-", dir="/tmp/opencode"))
    workspace = base / "ws"
    workspace.mkdir()
    home = base / "home"
    home.mkdir()
    state_dir = base / "state"
    (state_dir / "run").mkdir(parents=True)
    try:
        turns = max(1, args.blocks // 3)
        session_id = run_turns(args.automata, workspace, home, args.python_path, turns)
        measure(
            args.automatad, workspace, state_dir, home, args.python_path, session_id
        )
    finally:
        shutil.rmtree(base, ignore_errors=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
