# Plan index

Workspace: `automata-tui` (project id `automata-tui`, root `.`, rust, default branch `main`).
Phase: pre-production, private only. See `ROADMAP.md`, `~/workspace/automata/AGENTS.md`
and the umbrella migration record `~/workspace/automata/MIGRATION.md`.

Roadmap themes are not milestones. A milestone is one behaviour-sized unit an
implementer can read cold and a reviewer can hold it to the item's words.
Milestones are approved by the operator; roadmap text never implies dates,
scope or public launch.

## Milestones

| # | Milestone | State | Items | Notes |
|---|-----------|-------|-------|-------|
| M1 | Runtime state hygiene: ignore the vault lock and knowledge index, gate tracked runtime state | built | 4 (M1.1=t1, M1.2=t5, M1.4=t4 done; t2 cancelled and re-issued as t5; M1.3 record closed) | items in [M1-runtime-state-hygiene.md](M1-runtime-state-hygiene.md); upstream harness gap recorded, not owned here |

## How an item is written

Each item names exactly one change, the evidence command a reviewer reruns, and
its `deps`. Two items that would write the same file are ordered, not parallel.
The plan agent composes the decomposition; it never moves an item between states.

## Open decisions (operator)

1. Which ROADMAP theme becomes the first milestone in this repo.
2. Whether `crates/automata-tui-mcp` is registered as its own project (child of
   `automata-tui`) or stays covered by the root project.

Resolved: the runtime lock at `.automata/vault/.automata-vault.lock` is ignored
by the tracked root `.gitignore` (line 12, M1.1), together with
`/.automata/knowledge/` (line 13, M1.4); see
`vault/internal/harness-observations.md` and `M1-runtime-state-hygiene.md`.
