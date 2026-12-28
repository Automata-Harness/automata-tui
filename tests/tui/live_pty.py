"""Drive the interactive TUI through a real PTY and check raw-mode rendering.

The interactive client enters crossterm raw mode, which disables output
newline translation. This test asserts the client paints frames with absolute
cursor positioning and screen clears, emits no raw newlines, supports both the
default colour path and NO_COLOR, and exits on Ctrl-C.
"""

import fcntl
import os
import pty
import re
import select
import struct
import subprocess
import sys
import termios
import time

root = os.path.abspath(os.path.join(os.path.dirname(__file__), "../.."))
target = os.environ.get("AUTOMATA_TARGET_DIR") or os.path.join(root, "target")
tui = os.path.join(target, "debug", "automata-tui")
port = sys.argv[1]
url = f"http://127.0.0.1:{port}"


def strip_ansi(data):
    return re.sub(rb"\x1b\[[0-9;?]*[A-Za-z]", b"", data)


def run_once(label, extra_env):
    env = dict(os.environ)
    env.pop("NO_COLOR", None)
    env["COLORTERM"] = "truecolor"
    env["TERM"] = "xterm-256color"
    env.update(extra_env)
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 36, 120, 0, 0))
    child = subprocess.Popen(
        [tui, "--backend", url],
        stdin=slave,
        stdout=slave,
        stderr=slave,
        env=env,
        close_fds=True,
    )
    os.close(slave)
    chunks = []
    deadline = time.time() + 1.0
    while time.time() < deadline:
        ready, _, _ = select.select([master], [], [], 0.05)
        if ready:
            try:
                data = os.read(master, 65536)
            except OSError:
                break
            if not data:
                break
            chunks.append(data)
    os.write(master, b"\x03")
    deadline = time.time() + 3.0
    while child.poll() is None and time.time() < deadline:
        ready, _, _ = select.select([master], [], [], 0.05)
        if ready:
            try:
                data = os.read(master, 65536)
            except OSError:
                break
            if not data:
                break
            chunks.append(data)
    try:
        code = child.wait(timeout=1)
    except subprocess.TimeoutExpired:
        child.kill()
        child.wait()
        raise AssertionError(f"{label}: Ctrl-C did not exit the TUI")
    try:
        while True:
            ready, _, _ = select.select([master], [], [], 0.05)
            if not ready:
                break
            data = os.read(master, 65536)
            if not data:
                break
            chunks.append(data)
    except OSError:
        pass
    os.close(master)
    output = b"".join(chunks)
    assert code == 0, f"{label}: exit code {code}"
    assert b"\x1b[2J\x1b[H" in output, (
        f"{label}: screen was not cleared before the first frame"
    )
    assert b"\n" not in output, f"{label}: raw-mode output contains a newline"
    assert b"\x1b[1;1H" in output, f"{label}: frame did not position the cursor"
    assert b"automata /" in strip_ansi(output), f"{label}: title missing"
    assert b"\x1b[38;2;" in output, f"{label}: colour escapes missing"
    return output


def run_plain():
    env = dict(os.environ)
    env["NO_COLOR"] = "1"
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 36, 120, 0, 0))
    child = subprocess.Popen(
        [tui, "--backend", url],
        stdin=slave,
        stdout=slave,
        stderr=slave,
        env=env,
        close_fds=True,
    )
    os.close(slave)
    chunks = []
    deadline = time.time() + 1.0
    while time.time() < deadline:
        ready, _, _ = select.select([master], [], [], 0.05)
        if ready:
            try:
                data = os.read(master, 65536)
            except OSError:
                break
            if not data:
                break
            chunks.append(data)
    os.write(master, b"\x03")
    deadline = time.time() + 3.0
    while child.poll() is None and time.time() < deadline:
        ready, _, _ = select.select([master], [], [], 0.05)
        if ready:
            try:
                data = os.read(master, 65536)
            except OSError:
                break
            if not data:
                break
            chunks.append(data)
    try:
        code = child.wait(timeout=1)
    except subprocess.TimeoutExpired:
        child.kill()
        child.wait()
        raise AssertionError("no-colour: Ctrl-C did not exit the TUI")
    try:
        while True:
            ready, _, _ = select.select([master], [], [], 0.05)
            if not ready:
                break
            data = os.read(master, 65536)
            if not data:
                break
            chunks.append(data)
    except OSError:
        pass
    os.close(master)
    output = b"".join(chunks)
    assert code == 0, f"no-colour: exit code {code}"
    assert b"\x1b[2J\x1b[H" in output, "no-colour: screen was not cleared"
    assert b"\n" not in output, "no-colour: raw-mode output contains a newline"
    assert b"\x1b[38;" not in output and b"\x1b[48;" not in output, (
        "no-colour: colour escapes emitted"
    )
    assert b"automata" in output and b"Conversation" in output, (
        "no-colour: title missing"
    )


run_once("colour", {})
run_plain()
print("tui live pty: colour + NO_COLOR frames clean")
