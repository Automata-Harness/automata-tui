#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"
command -v python3 >/dev/null || {
    echo "config: python3 missing" >&2
    exit 2
}
python3 scripts/gates/check_ci_config.py
python3 scripts/gates/check_ci_config_test.py
python3 scripts/gates/license_headers.py --check
python3 scripts/gates/license_headers.py --self-test
python3 scripts/check_commit_msg_test.py
python3 scripts/gates/lint_policy_test.py
python3 scripts/gates/lint_policy.py --root .
python3 scripts/ci/hygiene_test.py
if [ -f scripts/ci/check_layers_test.py ]; then python3 scripts/ci/check_layers_test.py; fi
python3 scripts/ops/source_is_release_test.py
