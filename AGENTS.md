# automata-tui agent notes

- Read the workspace-wide pre-production policy: `~/workspace/automata/AGENTS.md`, and the umbrella migration record: `~/workspace/automata/MIGRATION.md`.
- Never make any repository public, publish packages publicly, or create public mirrors.
- Pre-production workflow (current): `main` is the active default branch; push directly to `main` for every repository. Each repository is one squashed root commit `chore: init v0.1`; re-squash and force-push `main` whenever history changes until the harness is production-ready. Production CI enforcement, rulesets, protected releases and public visibility activate only then.
- Branch flow: pre-production development happens directly on `main`; direct pushes to `main` are always allowed. The PR and release-gated flow waits for production readiness.
- Commit format: Angular (`type(scope): lowercase imperative description`), DCO `Signed-off-by:` trailer; `BREAKING CHANGE:` footer for breaks; no `type!:`.
- Gate contract: exit 0 clean, 1 violation, 2 cannot-run; no silent skip; CI required check `ci-required`; same local script.
- No secrets/sessions/runtime state/built binaries committed. Keep `.automata` config tracked only, runtime under ignored state paths.
- Do not use destructive git commands (`git stash`, `git reset --hard`, `git checkout -- <path>`, `git clean`) on live worktrees. The only intentional history rewrite is the pre-production single-commit squash and force-push to `main`.
