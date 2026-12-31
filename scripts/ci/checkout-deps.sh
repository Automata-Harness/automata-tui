#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Clone pinned sibling repositories required by this component workspace.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"
[ -f deps.toml ] || {
    echo "checkout-deps: deps.toml missing" >&2
    exit 2
}
TARGET_ROOT="$(cd "$ROOT/.." && pwd)"
if [ -n "${AUTOMATA_SUBMODULE_TOKEN:-}" ]; then
    git_count="${GIT_CONFIG_COUNT:-0}"
    git_next=$((git_count + 1))
    export GIT_CONFIG_COUNT="$git_next"
    export "GIT_CONFIG_KEY_${git_count}=url.https://x-access-token:${AUTOMATA_SUBMODULE_TOKEN}@github.com/.insteadOf"
    export "GIT_CONFIG_VALUE_${git_count}=https://github.com/"
    git config --global url."https://x-access-token:${AUTOMATA_SUBMODULE_TOKEN}@github.com/".insteadOf "https://github.com/"
fi
mapfile -t entries < <(
    python3 - "$ROOT/deps.toml" <<'PY'
import sys
import tomllib

data = tomllib.loads(open(sys.argv[1], encoding="utf-8").read())
for name, entry in sorted(data.get("repo", {}).items()):
    print(name, entry["repository"], entry["commit"])
PY
)
go_roots=()
if [ -f "$ROOT/go.mod" ]; then
    go_roots+=("$ROOT")
fi
for entry in "${entries[@]}"; do
    read -r name repository commit <<<"$entry"
    target="$TARGET_ROOT/$name"
    if [ ! -d "$target/.git" ] && [ ! -f "$target/.git" ]; then
        git clone --filter=blob:none "https://github.com/$repository.git" "$target"
    fi
    actual=$(git -C "$target" rev-parse HEAD 2>/dev/null || true)
    if [ "$actual" != "$commit" ]; then
        git -C "$target" fetch --depth 1 origin "$commit"
        git -C "$target" checkout --detach "$commit"
    fi
    if [ -f "$target/go.mod" ]; then
        go_roots+=("$target")
    fi
done
if [ "${#go_roots[@]}" -gt 0 ]; then
    if [ ! -f "$TARGET_ROOT/go.work" ]; then
        {
            printf 'go 1.22\n\nuse (\n'
            for dep in "${go_roots[@]}"; do
                printf '    ./%s\n' "$(basename "$dep")"
            done
            printf ')\n'
        } >"$TARGET_ROOT/go.work"
    fi
fi
echo "checkout-deps: pinned sibling repositories ready"
