#!/usr/bin/env bash
# Headless TUI MCP gate: deterministic paths, explorer coverage, fuzzing and
# fault-injection proof, followed by a hard coverage assertion.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"
GATE_CONFIG="$(mktemp -d /tmp/opencode/replen-tui-mcp-config-XXXXXX)"
GATE_HOME="$(mktemp -d /tmp/opencode/replen-tui-mcp-home-XXXXXX)"
GATE_BUNDLE="$(mktemp -d /tmp/opencode/replen-tui-mcp-plugins-XXXXXX)"
GATE_AGENT_FIXTURES="$(mktemp -d /tmp/opencode/replen-tui-mcp-agent-fixtures-XXXXXX)"
export XDG_CONFIG_HOME="$GATE_CONFIG"
export REPLEN_HOME="$GATE_HOME"
export REPLEN_BUNDLED_PLUGINS="$GATE_BUNDLE"
export REPLEN_AGENT_FIXTURES="$GATE_AGENT_FIXTURES"
OVERRIDE_ACTIVE=0
cleanup_gate_config() {
    if [ "${OVERRIDE_ACTIVE:-0}" = 1 ] && [ -n "${DAEMON:-}" ]; then
        "$DAEMON/scripts/cargo-local-override.sh" disable >/dev/null 2>&1 || true
    fi
    rm -rf "$GATE_CONFIG" "$GATE_HOME" "$GATE_BUNDLE" "$GATE_AGENT_FIXTURES"
}
trap cleanup_gate_config EXIT
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
export REPLEN_TARGET_DIR="$TARGET"
resolve_sibling() {
    local name="$1"
    for candidate in "$ROOT/../replen-$name" "$ROOT/../$name" "$ROOT/../../components/$name" "$ROOT/../components/$name" "$ROOT/components/$name"; do
        if [ -d "$candidate" ]; then
            (cd "$candidate" && pwd)
            return 0
        fi
    done
    echo "mcp.sh: cannot find $name beside $ROOT" >&2
    return 2
}
resolve_plugin_sdk() {
    for candidate in "$ROOT/../replen-plugin-sdk" "$ROOT/../plugin-sdk" "$ROOT/../../plugins/sdk" "$ROOT/../../components/plugins/sdk" "$ROOT/../components/plugins/sdk" "$ROOT/plugins/sdk"; do
        if [ -f "$candidate/examples/command-plugin/main.go" ]; then
            (cd "$candidate" && pwd)
            return 0
        fi
    done
    echo "mcp.sh: cannot find replen-plugin-sdk beside $ROOT" >&2
    return 2
}
resolve_plugin_source() {
    local name="$1"
    for candidate in "$ROOT/../replen-plugin-$name" "$ROOT/../plugins/$name" "$ROOT/../../plugins/$name" "$ROOT/../components/plugins/$name" "$ROOT/components/plugins/$name"; do
        if [ -f "$candidate/plugin.toml" ]; then
            (cd "$candidate" && pwd)
            return 0
        fi
    done
    echo "mcp.sh: cannot find plugin source $name beside $ROOT" >&2
    return 2
}
BASE="$(resolve_sibling base)"
DAEMON="$(resolve_sibling daemon)"
for candidate in "$BASE/python" "$ROOT/../replen-base/python" "$ROOT/../base/python" "$ROOT/../../components/base/python"; do
    if [ -d "$candidate/replen_runtime" ]; then
        REPLEN_PYTHON_PATH="$(cd "$candidate" && pwd)"
        export REPLEN_PYTHON_PATH
        break
    fi
done
[ -n "${REPLEN_PYTHON_PATH:-}" ] || {
    echo "mcp.sh: cannot find Base python runtime" >&2
    exit 2
}
TUI_MCP="$(resolve_sibling tui-mcp)"
CARGO_TARGET_DIR="$TARGET" cargo build -q --manifest-path "$ROOT/Cargo.toml" --bin replen-tui
CARGO_TARGET_DIR="$TARGET" cargo build -q --manifest-path "$TUI_MCP/Cargo.toml" --bin replen-tui-mcp
if [ -x "$DAEMON/scripts/cargo-local-override.sh" ]; then
    "$DAEMON/scripts/cargo-local-override.sh" enable "$BASE" "$DAEMON" >/dev/null
    OVERRIDE_ACTIVE=1
fi
# cargo reads .cargo/config.toml from the working directory, so the daemon
# build runs from its own checkout where the local-base override lives.
if [ "$OVERRIDE_ACTIVE" = 1 ]; then
    (cd "$DAEMON" && CARGO_TARGET_DIR="$TARGET" cargo build -q -p replen-daemon -p replen-cli -p replen-web)
else
    (cd "$DAEMON" && CARGO_TARGET_DIR="$TARGET" cargo build -q --locked -p replen-daemon -p replen-cli -p replen-web)
fi
if [ "$OVERRIDE_ACTIVE" = 1 ]; then
    "$DAEMON/scripts/cargo-local-override.sh" disable >/dev/null
    OVERRIDE_ACTIVE=0
fi
CARGO_TARGET_DIR="$TARGET" cargo build -q --manifest-path "$BASE/Cargo.toml" --locked -p replen-sandbox-exec
for spec in ui-panels:replen-ui todo:replen-todo goal:replen-goal; do
    src_name="${spec%%:*}"
    plugin_id="${spec#*:}"
    src="$(resolve_plugin_source "$src_name")"
    entry="$(
        python3 - "$src/plugin.toml" <<'PLUGIN_ENTRY'
import sys, tomllib
with open(sys.argv[1], "rb") as handle:
    print(tomllib.load(handle)["entry"])
PLUGIN_ENTRY
    )"
    mkdir -p "$GATE_BUNDLE/$plugin_id"
    cp "$src/plugin.toml" "$GATE_BUNDLE/$plugin_id/plugin.toml"
    (cd "$src" && go build -o "$GATE_BUNDLE/$plugin_id/$entry" .)
done
SDK="$(resolve_plugin_sdk)"
AGENT_PLUGIN="$GATE_AGENT_FIXTURES/example-command"
mkdir -p "$AGENT_PLUGIN"
cp "$SDK/examples/command-plugin/main.go" "$AGENT_PLUGIN/main.go"
cat >"$AGENT_PLUGIN/go.mod" <<GO_MOD
module agent-fixture-example-command

go 1.22

require github.com/replen-harness/replen-plugin-sdk v0.0.0

replace github.com/replen-harness/replen-plugin-sdk => $SDK
GO_MOD
(cd "$AGENT_PLUGIN" && go build -o example-command .)
python3 tests/tui/mcp.py
python3 tests/tui/mcp_terminal.py
python3 tests/tui/mcp_complete.py
python3 tests/tui/explore.py
python3 tests/tui/fuzz.py 8 18
python3 tests/tui/faults.py
python3 tests/tui/agents_e2e.py
python3 tests/tui/background_job.py
python3 - <<'PY'
import json
from pathlib import Path
artifact = Path('tests/tui/artifacts/mcp')
coverage = json.loads((artifact / 'coverage.json').read_text())
fuzz = json.loads((artifact / 'fuzz.json').read_text())
faults = json.loads((artifact / 'faults.json').read_text())
agents = json.loads((artifact / 'agents' / 'report.json').read_text())
assert coverage['paths_passed'] == coverage['paths_total'], coverage['paths_failed']
assert coverage['transition_coverage'] == 1.0, coverage['transition_coverage']
assert not coverage['missing_categories'], coverage['missing_categories']
assert coverage['vocabulary']['ok'], coverage['vocabulary']
assert not coverage['unmodeled_transitions'], coverage['unmodeled_transitions']
assert coverage['observed_transitions'] == coverage['modeled_transitions']
assert not fuzz['failures'] and fuzz['seeds'] >= 8, fuzz
assert not faults['survived'] and len(faults['caught']) == faults['total'] >= 14, faults
assert agents['passed'] == agents['total'] == 2, agents
assert not agents['failed'] and not agents['cannot_run'], agents
background = json.loads((artifact / 'agents' / 'background-job-report.json').read_text())
assert background['passed'] is True, background
shots = agents['screenshots']
assert len(shots) >= 6 and all(Path(path).is_file() for path in shots), shots
for name in ('coverage.md', 'coverage.json', 'fuzz.json', 'faults.json'):
    assert (artifact / name).is_file(), name
pngs = list((artifact / 'explorer').glob('*.png'))
assert len(pngs) >= coverage['paths_total'], f'expected explorer screenshots, found {len(pngs)}'
themes = ('signal', 'dracula', 'one-dark', 'tokyo-night-storm',
          'github-light', 'rose-pine-moon')
views = ('conversation', 'repl', 'system', 'symbols', 'subagents', 'plugins', 'mcp')
styles_dir = artifact / 'styles'
for theme in themes:
    for view in views:
        assert (styles_dir / f'style-{theme}-{view}.png').is_file(), (theme, view)
        assert (styles_dir / f'style-{theme}-{view}.ansi').is_file(), (theme, view)
assert len(list(styles_dir.glob('style-*.png'))) == 42
for theme in themes:
    assert (styles_dir / f'narrow-{theme}-80x24.png').is_file(), theme
assert (styles_dir / 'no-color-paper-editorial.png').is_file()
assert '38;2;' not in (styles_dir / 'no-color-paper-editorial.ansi').read_text()
print(f"tui mcp gate: {coverage['paths_passed']}/{coverage['paths_total']} paths, "
      f"{coverage['transitions_total']} transitions, {len(pngs)} explorer screenshots, "
      f"42 style-matrix screenshots, {len(faults['caught'])} faults caught, "
      f"{fuzz['seeds']} fuzz seeds, {agents['passed']}/{agents['total']} agent scenarios")
PY
