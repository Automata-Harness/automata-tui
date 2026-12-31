## Summary

<!-- What changed and why. Link the issue/work item and owning repository. -->

## Test evidence

<!-- Commands run and results. The required check is ci-required. -->

## Checklist

- [ ] This PR targets `dev` (feature/fix) or `main` from `dev` (release).
- [ ] The branch is linear (rebased on base; no merge commits).
- [ ] One owner/maintainer approval and all required checks are present.
- [ ] PR title and commits follow Angular format (`type(scope): lowercase imperative description`).
- [ ] Commits are DCO signed off (`Signed-off-by:`).
- [ ] The repository's gates are green; for Rust, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`, rustdoc `-D warnings` and tests.
- [ ] No new `#[allow]` or `#[expect]`; lint suppressions are not accepted.
- [ ] README and package metadata updated when a published package changes.
- [ ] No secrets, sessions, runtime state, or built binaries added.
- [ ] Local/same-as-CI gates run and green (missing tool = exit 2, never green).
- [ ] Security-sensitive changes follow `SECURITY.md`.
