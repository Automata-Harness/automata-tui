# TUI agent scenarios

The `agents_e2e.py` suite drives a real daemon, kernel, sandbox, todo plan
tool, plugin host and TUI through `automata-tui-mcp`. Only the model is
scripted: `scripted_model.py` is a local [OI]-compatible server that answers
by agent role and prompt substring, records every request and plays `repl`
tool calls with the same SSE frames as the daemon's own mock transport.

## Running

The suite needs the prebuilt example plugin fixture:

```bash
bash tests/tui/mcp.sh
```

`mcp.sh` builds the fixture under `AUTOMATA_AGENT_FIXTURES`, exports it, runs
the suite and checks `tests/tui/artifacts/mcp/agents/report.json`. To run only
the agent suite after building the fixture yourself:

```bash
AUTOMATA_AGENT_FIXTURES=/path/to/fixtures python3 tests/tui/agents_e2e.py
```

Without `AUTOMATA_AGENT_FIXTURES` the plugin scenario exits 2 (cannot run);
the code-fix scenario still runs.

## Scenarios

- **code-fix**: the plan agent reads `calc.py` and `test_calc.py`, probes a
  refused `ai.fs.edit`, and drafts `.automata/plans/default.json` with the
  todo plan tools. The test asserts the plan request carries the todo plan
  workflow, the plan cells call `plan_set_meta`/`adr_add`/`add_task`/
  `validate_plan`, and the draft leaves the ADR unattested. It performs the
  human attestation/decision/accept step, switches to the build agent, which
  claims `t1`, fixes `calc.py`, runs `python3 -m unittest -q test_calc.py`,
  records passing evidence and completes the task.
- **plugin**: the plan agent drafts the install plan and proves a direct write
  under `.automata/plugins` is refused. The build agent writes the manifest,
  moves the prebuilt SDK example binary with `/usr/bin/mv`, records evidence
  and completes the task.

## Todolist tab

The code-fix scenario also checks the plugin projection end to end. An empty
todolist tab is absent; after the plan file exists the tab strip contains
`Todolist <count>`. Clicking it opens the panel with the plan name and status,
the goal, the task label, the status glyph, the description, the evidence and
the ADR reference. The test captures `code-fix-todolist.png` at 150x42 and
`code-fix-todolist-80x24.png`; the narrow frame keeps the tab, the plan header
and the task/evidence visible.

## Live plan scenario

`plan_live.py` is opt-in and never part of the gate:

```bash
AUTOMATA_LIVE_PLAN=1 \
AUTOMATA_LIVE_DAEMON=/path/to/automatad \
python3 tests/tui/plan_live.py --label before --expect before
AUTOMATA_LIVE_PLAN=1 \
python3 tests/tui/plan_live.py --label after --expect after
```

It uses the provider and credentials under `~/.automata`, a temporary home and
workspace, and the plugin bundle named by `AUTOMATA_LIVE_BUNDLE` (default
`/tmp/opencode/automata-plan-bundle`). It records the plan tool calls, the
plan file, the validation result, the source hash and the Todolist screenshots
in `tests/tui/artifacts/mcp/agents/live-plan-<label>.json`. The `before`
expectation passes only when the agent did not call the plan tools and wrote no
plan file; the `after` expectation passes only when every structural check and
the tab check pass.

## Background REPL-Tool scenario

`background_job.py` drives a real daemon through a scripted model. The first
cell starts `ai.proc.run(..., background=True)` and keeps the job handle; a
later cell writes unrelated work; the final cell calls `job.wait()`, records
the exit code and answers. The test checks `bg.out`, `main.out`, `job.status`,
the job handle in the tool results and a screenshot. It writes
`tests/tui/artifacts/mcp/agents/background-job-report.json` and runs in
`tests/tui/mcp.sh` after the two agent scenarios.

## Assertions and artifacts

Each scenario checks the recorded model requests (role prompt, switch notice),
the daemon transcript cells (refusals and successes), the plan file on disk,
the generated code or plugin files and the TUI screens. Screenshots, plan
snapshots, `report.json` and `requests.json` are written under
`tests/tui/artifacts/mcp/agents/`.

## Adding a scenario

1. Add a script with `model.add(role, prompt_substring, [Repl(...), Answer(...)])`.
2. Use `RealDaemon` with the fixture files and copies; the todo tool package
   and its trust pin are installed automatically.
3. Finish with `STOP` on the final answer so the run closes.
4. Assert disk state, plan state, cell outcomes, request roles and the TUI
   screen, then include screenshots in the returned report.
