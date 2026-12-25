# Maintainers, rotation and triage

The owner is the sole member of <code>owners</code> until additional maintainers
are explicitly added. Current owner: <code>@flouffy0</code> (organization owner;
release authority team <code>@Automata-Harness/owners</code>). Maintainer team
<code>@Automata-Harness/maintainers</code> and triage team
<code>@Automata-Harness/triage</code> exist in the organization membership
policy; additions/removals require owner approval and a governance record.

## Rotation

- Owner: final authority for <code>main</code>, releases, visibility, secrets,
  rulesets, security response and break-glass actions.
- Maintainer rotation: primary triage/review maintainer rotates monthly on the
  first business day; the owner is the fallback when no rotation is recorded.
- Triage rotation: weekly review of <code>status/needs-triage</code> and
  <code>needs-triage</code> labels, stale/blocked issues and security routing.
- Record rotation/ownership changes in this file and CODEOWNERS in the same
  commit; never leave an unowned rotation.

## Triage and response targets (owner sign-off pending)

- Acknowledge new issues/support requests within 2 business days.
- Initial severity/priority/area triage within 5 business days; apply
  <code>bug</code>/<code>enhancement</code>, <code>area/_</code>,
  <code>priority/_</code>, <code>size/_</code> and <code>status/_</code> labels.
- Security reports route immediately to [SECURITY.md](SECURITY.md); do not
  discuss exploit details in issues.
- Release cadence and changelog process are defined in [ROADMAP.md](ROADMAP.md);
  owners approve releases and any visibility change.
