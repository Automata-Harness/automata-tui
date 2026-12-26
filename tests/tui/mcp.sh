#!/usr/bin/env bash
# Headless TUI MCP gate: deterministic paths, explorer coverage, fuzzing and
# fault-injection proof, followed by a hard coverage assertion.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"
GATE_CONFIG="$(mktemp -d /tmp/opencode/automata-tui-mcp-config-XXXXXX)"
GATE_HOME="$(mktemp -d /tmp/opencode/automata-tui-mcp-home-XXXXXX)"
GATE_BUNDLE="$(mktemp -d /tmp/opencode/automata-tui-mcp-plugins-XXXXXX)"
export XDG_CONFIG_HOME="$GATE_CONFIG"
export AUTOMATA_HOME="$GATE_HOME"
export AUTOMATA_BUNDLED_PLUGINS="$GATE_BUNDLE"
cleanup_gate_config() { rm -rf "$GATE_CONFIG" "$GATE_HOME" "$GATE_BUNDLE"; }
trap cleanup_gate_config EXIT
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
export AUTOMATA_TARGET_DIR="$TARGET"
resolve_sibling() {
    local name="$1"
    for candidate in "$ROOT/../automata-$name" "$ROOT/../$name" "$ROOT/../../components/$name" "$ROOT/../components/$name" "$ROOT/components/$name"; do
        if [ -d "$candidate" ]; then
            (cd "$candidate" && pwd)
            return 0
        fi
    done
    echo "mcp.sh: cannot find $name beside $ROOT" >&2
    return 2
}
resolve_plugin_source() {
    local name="$1"
    for candidate in "$ROOT/../automata-plugin-$name" "$ROOT/../plugins/$name" "$ROOT/../../plugins/$name" "$ROOT/../components/plugins/$name" "$ROOT/components/plugins/$name"; do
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
for candidate in "$BASE/python" "$ROOT/../automata-base/python" "$ROOT/../base/python" "$ROOT/../../components/base/python"; do
    if [ -d "$candidate/automata_runtime" ]; then
        AUTOMATA_PYTHON_PATH="$(cd "$candidate" && pwd)"
        export AUTOMATA_PYTHON_PATH
        break
    fi
done
[ -n "${AUTOMATA_PYTHON_PATH:-}" ] || {
    echo "mcp.sh: cannot find Base python runtime" >&2
    exit 2
}
CARGO_TARGET_DIR="$TARGET" cargo build -q -p automata-tui -p automata-tui-mcp
CARGO_TARGET_DIR="$TARGET" cargo build -q --manifest-path "$DAEMON/Cargo.toml" --locked -p automata-daemon -p automata-cli -p automata-web
CARGO_TARGET_DIR="$TARGET" cargo build -q --manifest-path "$BASE/Cargo.toml" --locked -p automata-sandbox-exec
for spec in ui-panels:automata-ui todo:automata-todo goal:automata-goal; do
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
python3 tests/tui/mcp.py
python3 tests/tui/mcp_terminal.py
python3 tests/tui/mcp_complete.py
python3 tests/tui/explore.py
python3 tests/tui/fuzz.py 8 18
python3 tests/tui/faults.py
python3 - <<'PY'
import json
from pathlib import Path
artifact = Path('tests/tui/artifacts/mcp')
coverage = json.loads((artifact / 'coverage.json').read_text())
fuzz = json.loads((artifact / 'fuzz.json').read_text())
faults = json.loads((artifact / 'faults.json').read_text())
assert coverage['paths_passed'] == coverage['paths_total'], coverage['paths_failed']
assert coverage['transition_coverage'] == 1.0, coverage['transition_coverage']
assert not coverage['missing_categories'], coverage['missing_categories']
assert coverage['vocabulary']['ok'], coverage['vocabulary']
assert not coverage['unmodeled_transitions'], coverage['unmodeled_transitions']
assert coverage['observed_transitions'] == coverage['modeled_transitions']
assert not fuzz['failures'] and fuzz['seeds'] >= 8, fuzz
assert not faults['survived'] and len(faults['caught']) == faults['total'] >= 14, faults
for name in ('coverage.md', 'coverage.json', 'fuzz.json', 'faults.json'):
    assert (artifact / name).is_file(), name
pngs = list((artifact / 'explorer').glob('*.png'))
assert len(pngs) >= coverage['paths_total'], f'expected explorer screenshots, found {len(pngs)}'
styles = ('ayu-slate', 'paper-editorial', 'phosphor-lab', 'orchid-blueprint',
          'nord-fjord', 'gruvbox-cabin', 'solarized-daylight', 'tokyo-signal',
          'mono-press', 'ember-atelier', 'cobalt-ledger', 'rose-dusk',
          'verdant-field', 'base16-tomorrow', 'atrium', 'foundry', 'nocturne')
views = ('conversation', 'repl', 'context', 'instructions', 'symbols', 'subagents', 'debug')
styles_dir = artifact / 'styles'
for style in styles:
    for view in views:
        assert (styles_dir / f'style-{style}-{view}.png').is_file(), (style, view)
        assert (styles_dir / f'style-{style}-{view}.ansi').is_file(), (style, view)
assert len(list(styles_dir.glob('style-*.png'))) == 119
for style in styles:
    assert (styles_dir / f'narrow-{style}-80x24.png').is_file(), style
assert (styles_dir / 'no-color-paper-editorial.png').is_file()
assert '38;2;' not in (styles_dir / 'no-color-paper-editorial.ansi').read_text()
print(f"tui mcp gate: {coverage['paths_passed']}/{coverage['paths_total']} paths, "
      f"{coverage['transitions_total']} transitions, {len(pngs)} explorer screenshots, "
      f"119 style-matrix screenshots, {len(faults['caught'])} faults caught, {fuzz['seeds']} fuzz seeds")
PY
