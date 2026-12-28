#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
export AUTOMATA_TARGET_DIR="$CARGO_TARGET_DIR"
# The web crate embeds generated frontend files; build the sibling daemon web bundle first.
DAEMON_WEB="$ROOT/../automata-daemon/scripts/build-web.sh"
if [ -x "$DAEMON_WEB" ]; then
    bash "$DAEMON_WEB"
fi
sh scripts/gates/shell_lint.sh
bash scripts/gates/format.sh
python3 scripts/gates/rust_deps.py
command -v cargo >/dev/null || {
    echo "gates: cargo missing" >&2
    exit 2
}
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
RUSTDOCFLAGS="-Dwarnings" cargo doc --workspace --no-deps --all-features --locked
cargo test --workspace --locked
bash tests/tui/mcp.sh
bash tests/tui/run.sh
node tests/tui/autostart.mjs
