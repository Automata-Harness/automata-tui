# SPDX-License-Identifier: MIT OR Apache-2.0
"""Deterministic OpenAI-compatible model server for the TUI agent tests.

The daemon, kernel, sandbox, permissions, plugin host and TUI stay real; only
the model is scripted. A script is bound to an agent role and a prompt
substring, and each model request consumes the next step. Tool calls use the
same frame shape as `automata-daemon`'s own `MockTransport`, so a scripted
turn exercises the production provider parser.
"""

from __future__ import annotations

import json
import threading
import urllib.request
from dataclasses import dataclass, field
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any, Self


@dataclass
class Repl:
    """One scripted `repl` tool call."""

    code: str
    call_id: str = "call_scripted"


@dataclass
class Answer:
    """One scripted final answer."""

    text: str


@dataclass
class RequestRecord:
    """What one model request carried and what the script answered."""

    index: int
    role: str
    system: str
    user: str
    tool_results: list[str]
    reply: dict[str, Any]
    system_checks: dict[str, bool] = field(default_factory=dict)


@dataclass
class Script:
    """One role/prompt script."""

    role: str
    prompt: str
    steps: list[Repl | Answer]
    consumed: int = 0


def message_text(message: dict[str, Any]) -> str:
    """Return the text of one chat message, flattening content parts."""
    content = message.get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        parts: list[str] = []
        for part in content:
            if isinstance(part, dict):
                text = part.get("text")
                if isinstance(text, str):
                    parts.append(text)
        return "\n".join(parts)
    return ""


def _assistant_role(system: str) -> str:
    if "You name coding sessions" in system:
        return "title"
    if "# Plan agent" in system:
        return "plan"
    if "# Implementer" in system:
        return "implementer"
    return "unknown"


class ScriptedModel:
    """A local, deterministic model endpoint for the agent scenarios."""

    def __init__(self, title: str = "Agent scenario") -> None:
        self.title = title
        self.scripts: list[Script] = []
        self.requests: list[RequestRecord] = []
        self.unexpected: list[str] = []
        self._lock = threading.Lock()
        self._server: ThreadingHTTPServer | None = None
        self._thread: threading.Thread | None = None
        self._next_request = 0

    def add(self, role: str, prompt: str, steps: list[Repl | Answer]) -> ScriptedModel:
        """Bind a script to a role and a substring of the user prompt."""
        self.scripts.append(Script(role, prompt, list(steps)))
        return self

    def start(self) -> ScriptedModel:
        """Start the loopback server and return this model."""
        model = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_args: Any) -> None:
                return

            def do_GET(self) -> None:
                if self.path.rstrip("/") in ("/v1/models", "/models"):
                    body = json.dumps(
                        {
                            "object": "list",
                            "data": [{"id": "fixture-model", "object": "model"}],
                        }
                    ).encode()
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                    return
                self.send_response(404)
                self.end_headers()

            def do_POST(self) -> None:
                length = int(self.headers.get("Content-Length", "0"))
                raw = self.rfile.read(length)
                model._handle(self, raw)

        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        server.daemon_threads = True
        self._server = server
        self._thread = threading.Thread(target=server.serve_forever, daemon=True)
        self._thread.start()
        return self

    @property
    def port(self) -> int:
        """The bound loopback port."""
        if self._server is None:
            raise RuntimeError("scripted model has not started")
        return int(self._server.server_address[1])

    @property
    def base_url(self) -> str:
        """The provider base URL."""
        return f"http://127.0.0.1:{self.port}/v1"

    def stop(self) -> None:
        """Stop the server and its thread."""
        if self._server is None:
            return
        self._server.shutdown()
        self._server.server_close()
        if self._thread is not None:
            self._thread.join(timeout=3)
        self._server = None
        self._thread = None

    def __enter__(self) -> Self:
        return self.start()

    def __exit__(self, *_exc: object) -> None:
        self.stop()

    def requests_for(
        self, role: str | None = None, prompt: str | None = None
    ) -> list[RequestRecord]:
        """Every recorded request, optionally filtered by role and prompt text."""
        with self._lock:
            records = list(self.requests)
        if role is not None:
            records = [record for record in records if record.role == role]
        if prompt is not None:
            records = [record for record in records if prompt in record.user]
        return records

    def tool_results_for(self, role: str, prompt: str) -> list[str]:
        """Every tool result observed on requests for one role/prompt script."""
        return [
            result
            for record in self.requests_for(role, prompt)
            for result in record.tool_results
        ]

    def _reply(self, role: str, user: str) -> Repl | Answer:
        if role == "title":
            return Answer(self.title)
        with self._lock:
            for script in self.scripts:
                if script.role != role or script.prompt not in user:
                    continue
                if script.consumed >= len(script.steps):
                    self.unexpected.append(
                        f"script exhausted for {role}: {script.prompt}"
                    )
                    return Answer("script exhausted")
                step = script.steps[script.consumed]
                script.consumed += 1
                return step
            self.unexpected.append(f"no script for {role}: {user[:160]}")
        return Answer("no script for this request")

    def _handle(self, handler: BaseHTTPRequestHandler, raw: bytes) -> None:
        try:
            payload = json.loads(raw or b"{}")
        except json.JSONDecodeError:
            payload = {}
        messages = payload.get("messages") if isinstance(payload, dict) else None
        messages = messages if isinstance(messages, list) else []
        system = ""
        for message in messages:
            if isinstance(message, dict) and message.get("role") == "system":
                system = message_text(message)
                break
        user = ""
        last_user = -1
        for index, message in enumerate(messages):
            if isinstance(message, dict) and message.get("role") == "user":
                last_user = index
                user = message_text(message)
        tool_results = [
            message_text(message)
            for message in messages[last_user + 1 :]
            if isinstance(message, dict) and message.get("role") == "tool"
        ]
        system_checks = {
            "plan_prompt": "automata-prompt role=plan" in system,
            "plan_workflow": "Write the plan through automata.todo" in system,
            "plan_accept_rule": "Never call `accept_plan`" in system,
            "todo_prompt": "automata.todo" in system,
        }
        role = _assistant_role(system)
        step = self._reply(role, user)
        with self._lock:
            index = self._next_request
            self._next_request += 1
            reply = (
                {"kind": "repl", "code": step.code}
                if isinstance(step, Repl)
                else {"kind": "answer", "text": step.text}
            )
            self.requests.append(
                RequestRecord(
                    index=index,
                    role=role,
                    system=system[:240],
                    user=user,
                    tool_results=tool_results,
                    reply=reply,
                    system_checks=system_checks,
                )
            )
        self._write(handler, payload, step)

    def _write(
        self,
        handler: BaseHTTPRequestHandler,
        payload: dict[str, Any],
        step: Repl | Answer,
    ) -> None:
        stream = payload.get("stream", True) is not False
        if not stream:
            message: dict[str, Any] = {"role": "assistant", "content": None}
            finish = "stop"
            if isinstance(step, Repl):
                message["content"] = "running the scripted cell"
                message["tool_calls"] = [
                    {
                        "id": step.call_id,
                        "type": "function",
                        "function": {
                            "name": "repl",
                            "arguments": json.dumps({"code": step.code}),
                        },
                    }
                ]
                finish = "tool_calls"
            else:
                message["content"] = step.text
            body = json.dumps(
                {
                    "id": "chatcmpl-scripted",
                    "object": "chat.completion",
                    "choices": [
                        {"index": 0, "message": message, "finish_reason": finish}
                    ],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 10},
                }
            ).encode()
            self._send(handler, "application/json", body)
            return
        frames: list[dict[str, Any]] = []
        if isinstance(step, Repl):
            frames.append(
                {
                    "choices": [
                        {
                            "index": 0,
                            "delta": {"content": "running the scripted cell"},
                        }
                    ]
                }
            )
            frames.append(
                {
                    "choices": [
                        {
                            "index": 0,
                            "delta": {
                                "tool_calls": [
                                    {
                                        "index": 0,
                                        "id": step.call_id,
                                        "type": "function",
                                        "function": {
                                            "name": "repl",
                                            "arguments": json.dumps(
                                                {"code": step.code}
                                            ),
                                        },
                                    }
                                ]
                            },
                        }
                    ]
                }
            )
            frames.append(
                {"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}
            )
        else:
            frames.append({"choices": [{"index": 0, "delta": {"content": step.text}}]})
            frames.append(
                {"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}
            )
        frames.append(
            {
                "choices": [],
                "usage": {"prompt_tokens": 10, "completion_tokens": 10},
            }
        )
        body = "".join(f"data: {json.dumps(frame)}\n\n" for frame in frames)
        body = (body + "data: [DONE]\n\n").encode()
        self._send(handler, "text/event-stream", body)

    @staticmethod
    def _send(handler: BaseHTTPRequestHandler, content_type: str, body: bytes) -> None:
        handler.send_response(200)
        handler.send_header("Content-Type", content_type)
        handler.send_header("Content-Length", str(len(body)))
        handler.send_header("Cache-Control", "no-cache")
        handler.end_headers()
        handler.wfile.write(body)


def self_test() -> int:
    """A manual smoke check for the server's SSE and tool-call frames."""
    model = ScriptedModel(title="Self test")
    model.add(
        "implementer",
        "hello",
        [Repl("21 * 2"), Answer("done")],
    )
    with model:
        request = urllib.request.Request(
            model.base_url + "/chat/completions",
            data=json.dumps(
                {
                    "model": "fixture-model",
                    "stream": True,
                    "messages": [
                        {"role": "system", "content": "# Implementer\n\nhello"},
                        {"role": "user", "content": "hello"},
                    ],
                }
            ).encode(),
            headers={"Content-Type": "application/json"},
        )
        with urllib.request.urlopen(request, timeout=3) as response:
            body = response.read().decode()
        if "tool_calls" not in body or "repl" not in body:
            print(body)
            return 1
        print("scripted model: ok")
    return 0


if __name__ == "__main__":
    raise SystemExit(self_test())
