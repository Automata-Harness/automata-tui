# Contributing

All repositories in this project are public. Follow
[GOVERNANCE.md](GOVERNANCE.md), [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) and
[SECURITY.md](SECURITY.md); publish releases only through the documented
release PR on `main`.

## Dev bootstrap and architecture map

From a checkout with the pinned toolchains (Rust 1.100, Python 3.14, optional
Go 1.22, Node 22 for web tests):

    bash scripts/ci/checkout-submodules.sh
    bash scripts/bootstrap-dev.sh

The umbrella owns docs, examples, release pins and integration tests. Component
source lives in pinned submodules: <code>components/base</code> (headless engine,
protocol, permissions, plugin host), <code>components/daemon</code> (CLI,
daemon, web backend), <code>components/tui</code>, <code>components/gui</code>,
Go plugin SDK/plugins under <code>plugins/</code> and Python REPL-Tools under
<code>repl-tools/</code>. See the umbrella docs/architecture.md and
[README.md](README.md). Never duplicate component source in the umbrella.

## Gates and checks

The shared gate contract is exit 0 clean, 1 violation, 2 cannot-run. A missing
tool is never green. Never use <code>--no-verify</code>.

- Umbrella code gate: <code>bash scripts/ci/gates.sh</code>; config/metadata:
  <code>bash scripts/gates/config.sh</code>; integration:
  <code>bash scripts/ci/integration_gate.sh</code>; install smoke:
  <code>bash packaging/install_smoke_test.sh</code>.
- Targeted checks are acceptable during iteration, but the relevant repository
  gates must pass before review/release.
- Formatting: cargo fmt, taplo, shfmt, gofmt, ruff, and prettier (generated
  reference pages are prettier-ignored).
- Run <code>bash scripts/install-hooks.sh</code> in a repository to install the
  commit-message hook. A missing hook is not a reason to bypass checks.

## Commits, DCO and PRs

Use Angular commit messages, not conventional-commit shorthand:

    type(scope): lowercase imperative description

Allowed types: <code>build</code>, <code>chore</code>, <code>ci</code>,
<code>docs</code>, <code>feat</code>, <code>fix</code>, <code>perf</code>,
<code>refactor</code>, <code>revert</code>, <code>style</code>,
<code>test</code>. Subject <=72 chars, body lines <=80. Use
<code>BREAKING CHANGE:</code> for breaks; <code>type!:</code> is refused.

Every commit needs a DCO trailer:

    Signed-off-by: Your Name <you@example.com>

Use <code>git commit -s</code> and check with <code>scripts/check-commit-msg
--message "..." --require-signoff</code>. All changes land through PRs: feature/fix PRs target <code>dev</code> and
release PRs go from <code>dev</code> to <code>main</code>. Every PR requires one
owner or maintainer approval and all required checks
(<code>ci-required</code>, <code>secret-scan</code>, <code>dependency-review</code>; plus
<code>source-is-release</code> on <code>main</code>). PR branches must be linear
(rebase on <code>origin/dev</code>, no merge commits). Keep PRs scoped,
link evidence, and never commit secrets, sessions, runtime state or binaries.

## Plugin and documentation contributions

- Plugin authoring: the umbrella docs/plugin-authoring.md and
  the umbrella docs/extensions.md. Go plugins use manifest v2 typed
  capabilities; Python REPL-Tools are Python-only and MCP servers are declarative.
- Docs style: start with the user outcome and quickstart; distinguish current
  behavior from proposed/owner-gated behavior; keep examples executable and
  links relative; run <code>python3 scripts/ci/check_docs_links.py</code> and
  the docs site checks in the umbrella docs/docs-site.md.
- Ownership/review: CODEOWNERS routes every change to <code>@Automata-Harness/owners</code> and <code>@Automata-Harness/maintainers</code>; one approval is required.
  Maintainer rotation, triage cadence and response targets are in
  [MAINTAINERS.md](MAINTAINERS.md) and the umbrella docs/community/triage.md.
- Release process: merge `dev` into `main` through a release PR, tag
  `v*` on `main`, then umbrella pin update/lockfiles -> release
  dry-run/sign/verify -> install smoke -> rollback rehearsal; see
  the umbrella docs/runbooks/release-component.md,
  the umbrella docs/runbooks/release-umbrella.md and
  [ROADMAP.md](ROADMAP.md).
- Start with issues labelled <code>good first issue</code>,
  <code>help wanted</code> or <code>documentation</code>; templates in
  <code>.github/ISSUE_TEMPLATE/</code> capture reproduction and diagnostics.
