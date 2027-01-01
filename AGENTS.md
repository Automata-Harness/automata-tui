# replen-tui - project facts

Read `~/workspace/replen/AGENTS.md` first; global policy is
`~/.config/opencode/AGENTS.md`.

Thin `replen-tui` binary package. Application logic, renderer and MCP harness
live in the sibling `replen-tui-lib` package.

The scripted integration tests remain under `tests/tui/`. Focused runs use
`tests/tui/run.sh`, `tests/tui/mcp.sh` and `node tests/tui/autostart.mjs`
after cargo tests; sibling base/daemon/plugin sources and `REPLEN_TARGET_DIR`
are expected.

Checkout `cargo run --bin replen-tui` builds the local path library and sibling
`replend` automatically; `REPLEN_NO_AUTOBUILD=1` disables this.

Commit with Angular + DCO as in the workspace policy. Keep secrets, runtime
state, caches and built binaries out of git.
