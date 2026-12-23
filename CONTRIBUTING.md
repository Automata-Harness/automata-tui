# Contributing

All repositories in this project are **private**. Do not publish source, packages, release assets, or mirrors publicly.

## Branches

- Pre-production: `main` is the default/active branch; push directly to `main`. History is one squashed root commit `chore: init v0.1` per repository.
- Production readiness later activates the PR/release-gated `dev` -> `main` flow, branch protections and required `ci-required` enforcement.

## Commits (Angular format)

Use Angular commit messages, not conventional-commit shorthand:

```
type(scope): lowercase imperative description
```

Allowed types: `build`, `chore`, `ci`, `docs`, `feat`, `fix`, `perf`, `refactor`, `revert`, `style`, `test`. Subject <= 72 chars, body lines <= 80 chars. Breaking changes use the `BREAKING CHANGE: <summary>` footer; `type!:` is refused. PR titles use the same checker because squash merge carries the title.

Every commit must carry a DCO sign-off:

```
Signed-off-by: Your Name <you@example.com>
```

Use `git commit -s`. Run `scripts/check-commit-msg --stdin --require-signoff < message` locally if needed.

## Local gates

The same commands CI runs are available locally; see `scripts/ci/` and the repository README/AGENTS.md. A missing tool is exit 2 (cannot run), never green. A gate that cannot run is fixed, not skipped. Never use `--no-verify` to bypass a hook.

## Pull requests

- Keep PRs scoped and explain what changed and how it was tested.
- A PR is mergeable only when `ci-required` is green and required reviews are present.
- Keep PRs draft until local checks and CI are green.
- Never commit secrets, tokens, sessions, runtime state, or built binaries.

## Security

Report vulnerabilities privately via GitHub private vulnerability reporting or the owner contact in `SECURITY.md`; do not open public issues for exploitable defects.
