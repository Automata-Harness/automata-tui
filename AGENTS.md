# automata-tui - project facts

Read `~/workspace/automata/AGENTS.md` first; global policy is
`~/.config/opencode/AGENTS.md`.

Terminal UI. Gate runs `tests/tui/mcp.sh`, `tests/tui/run.sh` and `node tests/tui/autostart.mjs` after cargo tests; focused runs use those scripts directly. Sibling base/daemon/plugin sources and `AUTOMATA_TARGET_DIR` are expected.

Commit with Angular + DCO as in the workspace policy. Keep secrets, runtime
state, caches and built binaries out of git.
