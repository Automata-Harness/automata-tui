# Governance

- **Owner** (`owners` team): final authority for `dev`, `main`, releases,
  visibility, secrets, rulesets and security responses.
- **Maintainers** (`maintainers` team): review and merge PRs into `dev` and
  `main`, and maintain the public repositories.
- **Contributors**: everyone can open PRs into `dev` (fork or branch), follow
  Angular commits, DCO sign-off and the gate contract. Direct pushes to `dev`
  and `main` are disabled.
- **Review**: every PR into `dev` or `main` requires at least one approval from
  an owner or maintainer through `CODEOWNERS`. Stale approvals are dismissed on
  push and the latest push must be approved.
- **Branches**: `dev` is the default integration branch and must stay linear;
  PR branches targeting `dev` must not contain merge commits (rebase on
  `origin/dev`). `main` is release-only: PRs must come from `dev` and are
  merged only by owners or maintainers with a merge commit.
- **Required checks**: `ci-required`, `secret-scan` and `dependency-review`
  on `dev`; the same plus `source-is-release` on `main`.
- **Releases**: merge `dev` into `main` through a release PR, then tag `v*`
  on `main`; tags are protected against update and deletion.
- **Break-glass**: owner-only, documented in the incident/PR and reviewed
  afterwards. There is no standing bypass.
