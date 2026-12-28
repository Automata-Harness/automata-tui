#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
# Lint every tracked shell script with the checked-in shellcheck policy.
#
# Exit codes: 0 clean, 1 shellcheck finding, 2 shellcheck or git missing.
set -eu
CDPATH='' cd -- "$(dirname -- "$0")/../.."
command -v git >/dev/null 2>&1 || {
    echo 'shell-lint: git missing' >&2
    exit 2
}
command -v shellcheck >/dev/null 2>&1 || {
    echo 'shell-lint: shellcheck missing' >&2
    exit 2
}
list=$(mktemp)
trap 'rm -f "$list"' EXIT
git ls-files | while IFS= read -r path; do
    case "$path" in
    *.sh) printf '%s\n' "$path" ;;
    *)
        case "${path##*/}" in *.*) continue ;; esac
        [ -f "$path" ] || continue
        IFS= read -r first <"$path" || first=
        case "$first" in
        '#!/bin/sh' | '#!/usr/bin/env sh' | '#!/bin/bash' | '#!/usr/bin/env bash') printf '%s\n' "$path" ;;
        *) ;;
        esac
        ;;
    esac
done >"$list"
if xargs shellcheck -x <"$list"; then
    echo "shell-lint: tracked shell scripts clean"
    exit 0
fi
exit 1
