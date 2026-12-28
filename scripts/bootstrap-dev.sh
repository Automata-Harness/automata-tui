#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Bootstrap a fresh clone: fetch pinned sibling repos and install hooks.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
if [ -f scripts/ci/checkout-deps.sh ]; then
    bash scripts/ci/checkout-deps.sh
fi
if [ -x scripts/install-hooks.sh ]; then
    bash scripts/install-hooks.sh >/dev/null
fi
echo "bootstrap-dev: component workspace ready"
