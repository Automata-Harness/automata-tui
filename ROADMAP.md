# Roadmap, release cadence and changelog process

## Current phase

Pre-production, private repositories only: <code>main</code> is the active
branch with one squashed root commit, workflows remain disabled, and no public
package, mirror, Pages or public release is enabled. Production activation is
owner-gated (see the umbrella docs/runbooks/production-activation.md).

## Themes

1. Local-first daily-driver parity across CLI, TUI, Web and GUI: sessions,
   plugins/addons, background work, notifications, search and opt-in memory.
2. Production hardening: signed local registry, identity/RBAC/admin model,
   audit/SIEM, budgets, chaos/fault matrix, performance and compatibility gates.
3. Enterprise readiness: live SSO/SCIM connectors, retention/encryption,
   deployment guides and independently audited compliance evidence.
4. Ecosystem and launch readiness: community docs, registry vetting, support
   and rollback runbooks, release evidence pack and owner go/no-go.

Items are tracked in the production-readiness plan and issue labels; owner
decisions and public launch dates are never implied by roadmap text.

## Release cadence and changelog

- No fixed public cadence while private. Release candidates are cut from a
  green pinned umbrella/component state and tagged only by the owner/release
  authority (<code>v0.1.0-rc.1</code> is the current private candidate checkpoint).
- Production release flow: component change -> component tag -> umbrella pin
  update/lockfiles -> release dry-run/sign/verify -> install smoke -> rollback
  rehearsal -> owner approval.
- [CHANGELOG.md](CHANGELOG.md) is generated from Angular commits by
  release-plz/git-cliff when the release flow runs; never hand-publish packages,
  mirrors or public release notes while private. Roadmap/changelog changes follow
  the same review/DCO process as code.
