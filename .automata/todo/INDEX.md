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
| - | *(none approved)* | - | - | index seeded; awaiting operator input |

## How an item is written

Each item names exactly one change, the evidence command a reviewer reruns, and
its `deps`. Two items that would write the same file are ordered, not parallel.
The plan agent composes the decomposition; it never moves an item between states.

## Open decisions (operator)

1. Which ROADMAP theme becomes the first milestone in this repo.
2. Whether `crates/automata-tui-mcp` is registered as its own project (child of
   `automata-tui`) or stays covered by the root project.
3. Runtime lock at `.automata/vault/.automata-vault.lock` is unignored; add
   `/.automata/vault/.automata-vault.lock` to `.gitignore` (see
   `vault/internal/harness-observations.md`).
