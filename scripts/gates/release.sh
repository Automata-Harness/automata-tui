#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"
TAG="${1:?usage: release.sh <tag>}"
command -v cargo >/dev/null || {
    echo "release: cargo missing" >&2
    exit 2
}
rm -rf dist
mkdir -p dist
cargo build --release --workspace --locked
for bin in target/release/*; do
    [ -f "$bin" ] && [ -x "$bin" ] || continue
    case "$bin" in
    *.so | *.d | *.rlib | *.rmeta) continue ;;
    esac
    name="$(basename "$bin")"
    [ "$name" = "build" ] || [ "$name" = "deps" ] || [ "$name" = "examples" ] || [ "$name" = "incremental" ] && continue
    magic=$(head -c 4 "$bin" 2>/dev/null || true)
    if [ "$magic" = "$(printf '\177ELF')" ]; then
        cp "$bin" "dist/$name"
    fi
done
git archive --format=tar.gz --prefix="${PWD##*/}-$TAG/" -o "dist/source-$TAG.tar.gz" HEAD
(cd dist && sha256sum ./* >SHA256SUMS)
echo "release: built $(find dist -maxdepth 1 -type f | wc -l) artifacts for $TAG"
