# Governance

- **Owner** (`owners` team, currently the repository owner): final authority for `main`, releases, visibility, secrets, rulesets, and security responses.
- **Maintainers** (`maintainers` team): pre-production private repos are owner-maintained with direct pushes to `main`; the production review and release-gate flow activates later.
- **Contributors**: follow Angular commits, DCO sign-off and the gate contract; pre-production commits land on `main` and the production PR flow activates later.

Decisions land as commits/PRs and records in docs. All repositories remain private and no publishing/public-release decision may be made without explicit owner approval. An emergency break-glass action is owner-only, documented, and reviewed afterwards.
