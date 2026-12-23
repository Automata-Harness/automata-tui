#!/usr/bin/env python3
"""Seeded state-machine fuzzer for the TUI through the headless MCP."""

import json
import random
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))

from mcp_client import McpError, TuiMcp  # noqa: E402

ARTIFACTS = HERE / "artifacts" / "mcp"
ARTIFACTS.mkdir(parents=True, exist_ok=True)

KEYS = [
    "esc",
    "enter",
    "backspace",
    "delete",
    "end",
    "home",
    "left",
    "right",
    "up",
    "down",
    "pageup",
    "pagedown",
    "tab",
    "shift+tab",
    "f1",
    "ctrl+p",
    "ctrl+f",
    "ctrl+o",
    "ctrl+b",
    "ctrl+t",
    "ctrl+u",
    "ctrl+w",
    "ctrl+n",
    "alt+t",
    "alt+p",
    "alt+a",
    "alt+d",
    "alt+j",
    "alt+k",
    "alt+r",
    "alt+x",
    "alt+n",
    "alt+1",
    "alt+2",
    "alt+3",
    "alt+4",
    "alt+5",
    "alt+6",
    "alt+7",
    "ctrl+tab",
    "ctrl+shift+tab",
    "j",
    "k",
    "r",
    "s",
    "t",
]
TEXTS = [
    "probe",
    "a?t normal",
    "界 wide",
    "12345",
    "hello world",
    "x",
    " ",
    "long-" + "x" * 40,
]
SCENARIOS = ["empty", "showcase", "long", "permission", "streaming", "error"]


def invariants(client, session, expected_cols, expected_rows):
    screen = client.screen(session)
    state = client.state(session)
    if not state["process"]["running"]:
        raise AssertionError(f"process exited unexpectedly: {state['process']}")
    if state["cols"] != expected_cols or state["rows"] != expected_rows:
        # The TUI applies resize asynchronously; accept a short settle, then check.
        deadline = time.time() + 1.5
        while time.time() < deadline:
            state = client.state(session)
            if state["cols"] == expected_cols and state["rows"] == expected_rows:
                break
            time.sleep(0.03)
        if state["cols"] != expected_cols or state["rows"] != expected_rows:
            raise AssertionError(
                f"dimensions {state['cols']}x{state['rows']} != {expected_cols}x{expected_rows}"
            )
    if len(screen["text"].splitlines()) > expected_rows:
        raise AssertionError(
            f"screen has {len(screen['text'].splitlines())} rows > {expected_rows}"
        )
    if state["raw_has_newline"]:
        raise AssertionError("raw-mode frame emitted a newline")
    if not state["raw_has_clear"]:
        raise AssertionError("first frame did not clear the screen")
    return state


def run_seed(seed, steps=20):
    rng = random.Random(seed)
    scenario = SCENARIOS[seed % len(SCENARIOS)]
    cols, rows = 120, 36
    trace = []
    with TuiMcp() as client:
        session = client.open(scenario, cols=cols, rows=rows)
        try:
            for step in range(steps):
                choice = rng.randrange(6)
                action = {}
                if choice == 0:
                    key = rng.choice(KEYS)
                    action = {"op": "keys", "keys": [key]}
                    client.keys(session, keys=[key])
                elif choice == 1:
                    text = rng.choice(TEXTS)
                    action = {"op": "keys", "text": text}
                    client.keys(session, text=text)
                elif choice == 2:
                    paste = rng.choice(
                        ["paste one", "line-a\nline-b", "界界", "a" * 30]
                    )
                    action = {"op": "keys", "paste": paste}
                    client.keys(session, paste=paste)
                elif choice == 3:
                    x = rng.randrange(1, cols + 1)
                    y = rng.randrange(1, rows + 1)
                    button = rng.choice(["left", "left", "wheel_up", "wheel_down"])
                    action = {
                        "op": "mouse",
                        "action": "click",
                        "x": x,
                        "y": y,
                        "button": button,
                    }
                    client.mouse(session, "click", x, y, button=button)
                elif choice == 4:
                    cols = rng.choice([60, 80, 99, 100, 120, 140])
                    rows = rng.choice([16, 20, 30, 36, 42])
                    action = {"op": "resize", "cols": cols, "rows": rows}
                    client.resize(session, cols, rows)
                else:
                    fixture_op = rng.choice(["step", "actions", "snapshot"])
                    action = {"op": "fixture", "fixture_op": fixture_op}
                    client.fixture(session, fixture_op)
                trace.append(action)
                # Poll invariants; resize needs a moment to apply in the event loop.
                deadline = time.time() + 2.0
                while True:
                    try:
                        invariants(client, session, cols, rows)
                        break
                    except AssertionError:
                        if time.time() > deadline:
                            raise
                        time.sleep(0.03)
            client.screenshot(
                session, f"fuzz-seed-{seed}", directory=ARTIFACTS / "fuzz"
            )
            return trace
        finally:
            try:
                client.close(session)
            except Exception:
                pass


def shrink(seed, trace):
    """Truncate the failing prefix to a smaller deterministic reproducer."""
    start = 0
    end = len(trace)
    while start < end:
        mid = (start + end) // 2
        candidate = trace[:mid]
        try:
            replay_trace(seed, candidate)
            start = mid + 1
        except Exception:
            end = mid
    return trace[: max(1, end)]


def replay_trace(seed, trace):
    rng = random.Random(seed)
    scenario = SCENARIOS[seed % len(SCENARIOS)]
    cols, rows = 120, 36
    with TuiMcp() as client:
        session = client.open(scenario, cols=cols, rows=rows)
        try:
            for action in trace:
                op = action["op"]
                if op == "keys":
                    args = {
                        k: action[k] for k in ("keys", "text", "paste") if k in action
                    }
                    client.keys(session, **args)
                elif op == "mouse":
                    client.mouse(
                        session,
                        action["action"],
                        action["x"],
                        action["y"],
                        button=action["button"],
                    )
                elif op == "resize":
                    cols, rows = action["cols"], action["rows"]
                    client.resize(session, cols, rows)
                elif op == "fixture":
                    client.fixture(session, action["fixture_op"])
                invariants(client, session, cols, rows)
        finally:
            try:
                client.close(session)
            except Exception:
                pass


def main():
    seeds = int(sys.argv[1]) if len(sys.argv) > 1 else 8
    steps = int(sys.argv[2]) if len(sys.argv) > 2 else 18
    failures = []
    for seed in range(seeds):
        try:
            trace = run_seed(seed, steps)
            print(f"ok seed {seed}: {len(trace)} steps")
        except Exception as error:  # noqa: BLE001
            print(f"FAIL seed {seed}: {error}")
            failures.append({"seed": seed, "error": str(error)})
    report = {
        "seeds": seeds,
        "steps_per_seed": steps,
        "failures": failures,
        "fixed_seeds": list(range(seeds)),
    }
    (ARTIFACTS / "fuzz.json").write_text(json.dumps(report, indent=2) + "\n")
    print()
    print(
        f"fuzz: {seeds - len(failures)}/{seeds} seeds passed ({seeds * steps} deterministic actions)"
    )
    if failures:
        sys.exit(1)


if __name__ == "__main__":
    main()
