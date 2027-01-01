# replen-tui - project facts

Read `~/workspace/replen/AGENTS.md` first; global policy is
`~/.config/opencode/AGENTS.md`.

Terminal UI. Gate runs `tests/tui/mcp.sh`, `tests/tui/run.sh` and `node tests/tui/autostart.mjs` after cargo tests; focused runs use those scripts directly. Sibling base/daemon/plugin sources and `REPLEN_TARGET_DIR` are expected.

Checkout `cargo run --release --bin replen-tui` builds the local path crates
and sibling `replend` automatically; `REPLEN_NO_AUTOBUILD=1` disables this.

Commit with Angular + DCO as in the workspace policy. Keep secrets, runtime
state, caches and built binaries out of git.
