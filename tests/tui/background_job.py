#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Real-daemon background REPL-Tool scenario.

The daemon, kernel, sandbox, permissions and TUI are real; only the model is
scripted. The first cell starts an `ai.proc.run(background=True)` job and keeps
its handle. A later cell writes unrelated work, and a later cell calls
`job.wait()`, records the exit code and answers. This proves the real daemon
keeps a background REPL-Tool handle across turns and collects it on demand.
"""

from __future__ import annotations

import json
import sys
import traceback
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from agents_e2e import (
    ARTIFACTS,
    Answer,
    RealDaemon,
    Repl,
    ScriptedModel,
    assert_clean,
    assert_true,
    cell_blocks,
    screenshot,
)

PROMPT = "Run the background fixture job for the TUI background test."
PREFIX = "Run the background fixture job"

FIRST_TURN = """job = ai.proc.run(argv=["/usr/bin/python3", "-c", "import time; time.sleep(0.6); open('bg.out','w').write('done')"], background=True)
job.id"""

OTHER_WORK = '''automata.fs.write(path="main.out", content="ready")
"ready"'''

WAIT_TURN = """result = job.wait()
exit_code = result.get("exit_code")
automata.fs.write(path="job.status", content=str(exit_code))
{"exit": exit_code, "stdout": result.get("stdout", "")}"""


def main() -> int:
    """Run the scenario and return the process exit code."""
    model = ScriptedModel(title="Background job test").start()
    report: dict[str, object] = {"passed": False, "checks": []}
    try:
        model.add(
            "implementer",
            PREFIX,
            [
                Repl(FIRST_TURN),
                Repl(OTHER_WORK),
                Repl(WAIT_TURN),
                Answer("The background job finished with exit code 0.\n\nSTOP"),
            ],
        )
        # The deferred job wakes the session after the answer. Answer that
        # wake with a stop instead of leaving the harness in its keep-running
        # turn; the wake can arrive before or after the answer above.
        model.add(
            "implementer",
            "<background-result>",
            [
                Answer(
                    "The background job finished and its handle is collected.\n\nSTOP"
                )
            ],
        )
        with RealDaemon("background-job", model, {}, []) as daemon:
            daemon.switch_agent("implementer")
            daemon.submit(PROMPT)
            assert_clean(daemon.client, daemon.session)
            bg = (daemon.workspace / "bg.out").read_text()
            main = (daemon.workspace / "main.out").read_text()
            status = (daemon.workspace / "job.status").read_text()
            assert_true(bg == "done", f"bg.out is {bg!r}")
            assert_true(main == "ready", f"main.out is {main!r}")
            assert_true(status == "0", f"job.status is {status!r}")
            requests = model.requests_for("implementer", PREFIX)
            tool_results = [
                result for record in requests for result in record.tool_results
            ]
            assert_true(
                any("call-" in result for result in tool_results),
                f"the job handle never reached the model: {tool_results}",
            )
            cells = cell_blocks(daemon.snapshot())
            assert_true(
                any("job.wait" in str(cell.get("code", "")) for cell in cells),
                "the model never called job.wait",
            )
            shot = screenshot(daemon.client, daemon.session, "background-job")
            report = {
                "passed": True,
                "bg_out": bg,
                "main_out": main,
                "job_status": status,
                "job_handle": True,
                "screenshot": shot,
                "screenshots": [shot],
                "cells": len(cells),
            }
    except Exception:  # noqa: BLE001 - the report carries the traceback
        report = {
            "passed": False,
            "traceback": traceback.format_exc(),
            "requests": [
                {
                    "role": record.role,
                    "user": record.user,
                    "tool_results": record.tool_results,
                    "reply": record.reply,
                }
                for record in model.requests
            ],
            "checks": [],
        }
    finally:
        model.stop()
        ARTIFACTS.mkdir(parents=True, exist_ok=True)
        target = ARTIFACTS / "background-job-report.json"
        target.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
        print(json.dumps(report, indent=2, sort_keys=True))
    return 0 if report.get("passed") else 1


if __name__ == "__main__":
    raise SystemExit(main())
