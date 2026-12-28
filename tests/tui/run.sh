#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
export AUTOMATA_TARGET_DIR="$TARGET"
cargo build -q -p automata-tui
WEB="${AUTOMATA_WEB:-$TARGET/debug/automata-web}"
if [ ! -x "$WEB" ]; then
    for manifest in "$ROOT/../automata-daemon/Cargo.toml" "$ROOT/components/daemon/Cargo.toml" "$ROOT/../daemon/Cargo.toml"; do
        if [ -f "$manifest" ]; then
            CARGO_TARGET_DIR="$TARGET" cargo build -q --manifest-path "$manifest" -p automata-web
            break
        fi
    done
fi
[ -x "$WEB" ] || {
    echo "run.sh: automata-web binary missing; set AUTOMATA_WEB" >&2
    exit 2
}
PORT="$(node -e "const net=require('net');const s=net.createServer();s.listen(0,'127.0.0.1',()=>{console.log(s.address().port);s.close()})")"
mkdir -p tests/tui/artifacts
"$WEB" --port "$PORT" --step-ms 20 >/tmp/automata-tui-backend.log 2>&1 &
SERVER=$!
trap 'kill "$SERVER" 2>/dev/null || true' EXIT
curl --retry 30 --retry-connrefused --retry-delay 0 -sf "http://127.0.0.1:$PORT/api/health" >/dev/null
"$TARGET/debug/automata-tui" --backend "http://127.0.0.1:$PORT" --width 120 --height 36 --once >tests/tui/artifacts/tui-showcase-120x36.txt
"$TARGET/debug/automata-tui" --backend "http://127.0.0.1:$PORT" --width 80 --height 24 --once >tests/tui/artifacts/tui-showcase-80x24.txt
"$TARGET/debug/automata-tui" --backend "http://127.0.0.1:$PORT" --width 40 --height 10 --once >tests/tui/artifacts/tui-too-small.txt
grep -q "automata /" tests/tui/artifacts/tui-showcase-120x36.txt
grep -q "Fix streamed parser" tests/tui/artifacts/tui-showcase-120x36.txt
grep -q "System" tests/tui/artifacts/tui-showcase-120x36.txt
grep -q "Plugins" tests/tui/artifacts/tui-showcase-120x36.txt
grep -q "MCP" tests/tui/artifacts/tui-showcase-120x36.txt
grep -q "Complete" tests/tui/artifacts/tui-showcase-120x36.txt
if grep -q "Debug raw" tests/tui/artifacts/tui-showcase-120x36.txt; then
    echo "Debug raw tab must be removed"
    exit 1
fi
grep -q "automata /" tests/tui/artifacts/tui-showcase-80x24.txt
if grep -q "Subagents (" tests/tui/artifacts/tui-showcase-80x24.txt; then
    echo "sidebar styles must not render"
    exit 1
fi
grep -q "terminal too small" tests/tui/artifacts/tui-too-small.txt
grep -q "60x16" tests/tui/artifacts/tui-too-small.txt
node tests/tui/interactions.mjs "$PORT"
node tests/tui/bridge.mjs "$PORT"
python3 tests/tui/live_pty.py "$PORT"
node tests/tui/multi_workspace.mjs
echo "tui frames: $(wc -l <tests/tui/artifacts/tui-showcase-120x36.txt) lines at 120x36"
