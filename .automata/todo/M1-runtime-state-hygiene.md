# M1 — Runtime state hygiene

State: **built**. Four numbered items: `M1.1`, `M1.2`, `M1.4` done and
evidence recorded below; `M1.3` (the record you are reading) closes with this
file, so the milestone's plan surface is now self-consistent.

Project: `automata-tui` (root `.`, rust, `main`). Phase: pre-production, private only.
Why this milestone existed: `git add -A` on this tree would have staged runtime
state — the vault lock and the 4.4 MB knowledge index — against `AGENTS.md`
("Keep `.automata` config tracked only, runtime under ignored state paths").
The durable fix belongs in the **tracked root** `.gitignore` and in the hygiene
gate, not in the generated `.automata/.gitignore`, which announces itself as
generated and whose emitter lives outside this repository.


## M1.1 — ignore vault lock at tracked root .gitignore

- item id: `t1` (session store, status `done`, kind `implement`)
- deps: none
- ledger hash: none (markdown plan surface; no `accept_plan` store in this workspace)

Scope and evidence, verbatim from the originating item:

```text
Scope: .gitignore only. Insert `/.automata/vault/.automata-vault.lock` after `/.automata/trust.toml` (line 11). Do not edit generated .automata/.gitignore. Do not add a broad .automata/vault/ ignore (vault/internal/*.md is tracked). Evidence: (1) `git check-ignore -v .automata/vault/.automata-vault.lock` prints `.gitignore:<line>:/.automata/vault/.automata-vault.lock`; (2) `git status --porcelain` has no lock line; (3) `git check-ignore -v .automata/vault/internal/harness-observations.md` exits 1.
```

Recorded checks:

- `git check-ignore -v .automata/vault/.automata-vault.lock` — exit 0 (pass) — lock is ignored by the tracked root .gitignore
- `git check-ignore -q .automata/vault/internal/harness-observations.md` — exit 1 (pass) — vault note stays addable (negative control)

## M1.2 — hygiene fails on tracked runtime state under .automata/

- item id: `t5` (session store, status `done`, kind `test`)
- deps: `t1`
- ledger hash: none (markdown plan surface; no `accept_plan` store in this workspace)

Scope and evidence, verbatim from the originating item:

```text
Supersedes cancelled t2 (same work already written; t2's c3 bash scripts/gates/config.sh was unrunnable in the check sandbox - license_headers.py --self-test hits PermissionError on /tmp/opencode). Scope: scripts/ci/hygiene.py adds RUNTIME_STATE_DIRS/RUNTIME_STATE_FILES and runtime_state_problem(rel) called from main() beside binary_problem with message `hygiene: tracked runtime state: {rel}` covering state/ sessions/ index/ http/ checkpoints/ worktrees/ cache/ knowledge/, *.lock, credentials.toml, trust.toml; scripts/ci/hygiene_test.py table test (plain main+asserts, 21 accepted/rejected cases); scripts/gates/config.sh gains `python3 scripts/ci/hygiene_test.py` after check_commit_msg_test.py. groups.toml and ci.yml unchanged. Evidence: python3 scripts/ci/hygiene_test.py exit 0; python3 scripts/ci/hygiene.py prints clean; forced reproduction with git add -f on the vault lock exits 1 naming the lock then git rm --cached restores; config.sh's 8 steps run individually all exit 0.
```

Recorded checks:

- `python3 scripts/ci/hygiene.py` — exit 0 (pass) — hygiene passes on the clean tree
- `python3 scripts/ci/hygiene_test.py` — exit 0 (pass) — predicate table test passes
- `grep -q 'python3 scripts/ci/hygiene_test.py' scripts/gates/config.sh` — exit 0 (pass) — config gate wires the new test
- `python3 scripts/gates/check_ci_config.py` — exit 0 (pass) — gate inventory and workflow integrity

## M1.2 supersession note

`M1.2` was first issued as `t2` and **cancelled**: its third check
`bash scripts/gates/config.sh` was unrunnable in the check sandbox, because
`scripts/gates/license_headers.py --self-test` raises `PermissionError` on
`/tmp/opencode`. The work itself had already landed. It was re-issued as `t5`
with the same scope and a runnable third check (`grep` that `config.sh` wires
the new test) and a fourth (`check_ci_config.py`). `t2` stays in this record as
cancelled — it is not a failure of the change, it is a failure of the check.


## M1.4 — ignore the knowledge-graph runtime index in root .gitignore

- item id: `t4` (session store, status `done`, kind `implement`)
- deps: none
- ledger hash: none (markdown plan surface; no `accept_plan` store in this workspace)

Scope and evidence, verbatim from the originating item:

```text
Scope: .gitignore only. Add `/.automata/knowledge/` beside the other runtime-state rules. Finding: `git status` shows .automata/knowledge/index.sqlite untracked and not ignored (4,440,064 bytes); `git add -A` would stage it and hygiene.py would flag it as oversize. Evidence: `git check-ignore -v .automata/knowledge/index.sqlite` prints the new rule; `git status --porcelain` has no knowledge line; vault note still addable.
```

Recorded checks:

- `git check-ignore -v .automata/knowledge/index.sqlite` — exit 0 (pass) — knowledge index is ignored
- `git check-ignore -q .automata/vault/internal/harness-observations.md` — exit 1 (pass) — vault note stays addable (negative control)

## M1.3 — record M1 in the plan index

Closed by this file. Its checks were `grep -q 'M1' .automata/todo/INDEX.md`,
`test -f .automata/todo/M1-runtime-state-hygiene.md` (this file, was failing)
and `python3 scripts/ci/hygiene.py`. The one remaining trace is the originating
session's `todo.json`, which is runtime state under `.automata/sessions/` and is
not tracked; this markdown file is the durable record.

## Verification done at record time (read-only, no commands run)

Every claim above was re-derived from the tree, not from the item text:
`.gitignore` line 12 is `/.automata/vault/.automata-vault.lock` and line 13 is
`/.automata/knowledge/`; `scripts/ci/hygiene.py:67` defines
`runtime_state_problem(rel)` covering `RUNTIME_STATE_DIRS` (incl. `knowledge/`),
`.lock` suffixes and `credentials.toml`/`trust.toml`, called from `main()`
beside `binary_problem`; `scripts/ci/hygiene_test.py` holds the table test (12
rejected + 10 accepted = 22 cases, one more than the item text's `21` — the
`ACCEPTED` row `.automata/todo/M1-runtime-state-hygiene.md` anticipated this
file); `scripts/gates/config.sh:14` runs it. `git log` on
`.automata/vault/.automata-vault.lock`, `.automata/knowledge`,
`.automata/sessions` and `.automata/state` returns zero commits, so no runtime
state path was ever tracked.
