#!/bin/sh
# Install this repository's commit-msg hook (Angular + DCO checker).
set -eu

CDPATH=
ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

command -v git >/dev/null 2>&1 || {
    echo "CANNOT RUN  git is not installed" >&2
    exit 2
}
git rev-parse --git-dir >/dev/null 2>&1 || {
    echo "CANNOT RUN  $ROOT is not a git repository" >&2
    exit 2
}

CONFIGURED=$(git config --get core.hooksPath 2>/dev/null || true)
if [ -n "$CONFIGURED" ]; then
    case "$CONFIGURED" in
    /*) RESOLVED=$CONFIGURED ;;
    *) RESOLVED="$ROOT/$CONFIGURED" ;;
    esac
    case "$RESOLVED" in
    "$ROOT"/*) ;;
    *)
        git config --unset core.hooksPath
        echo "reclaimed core.hooksPath: $CONFIGURED was outside this checkout"
        ;;
    esac
fi

HOOKS=$(git rev-parse --git-path hooks)
mkdir -p "$HOOKS"
MARKER="# installed by scripts/install-hooks.sh"
target="$HOOKS/commit-msg"
if [ -f "$target" ] && ! grep -qF "$MARKER" "$target" 2>/dev/null; then
    echo "REFUSED  $target exists and was not written by this script" >&2
    exit 1
fi
cat >"$target" <<'HOOK'
#!/bin/sh
# installed by scripts/install-hooks.sh
here=$(git rev-parse --show-toplevel 2>/dev/null || pwd)
checker="$here/scripts/check-commit-msg"
if [ ! -x "$checker" ]; then
    echo "commit-msg: cannot find scripts/check-commit-msg" >&2
    exit 2
fi
exec "$checker" --file "$1"
HOOK
chmod +x "$target"
echo "installed commit-msg"
