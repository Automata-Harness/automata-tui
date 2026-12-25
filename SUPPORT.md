# Support

This is a **private pre-production project**. Ask the owner through the private
organization channel; do not open public issues or discussions, publish logs
containing credentials/session data, or create public mirrors. A public status
page and support portal are enabled only after an explicit owner visibility
decision.

## Before asking for help

1. Read the umbrella troubleshooting, tutorial and install docs under docs/
   when present (install.md, tutorial.md, troubleshooting.md).
2. Run <code>automata doctor --root &lt;workspace&gt; --json</code> and
   <code>automata config check --root &lt;workspace&gt;</code>.
3. For diagnostics, create a redacted bundle with <code>automata support
   --root &lt;workspace&gt; --out &lt;new-dir&gt; --json</code>, inspect it
   locally, then share only the needed files through the private channel.
   Never attach raw credentials, session logs or personal data.

## Routing

- Security vulnerability: follow [SECURITY.md](SECURITY.md); do not use public
  issues.
- Bug or regression: use the bug issue template with reproduction, expected
  result, commit and redacted diagnostics.
- Feature/design request: use the feature template and name the owning
  repository.
- Plugin/automation issue: use the plugin template with plugin name/version,
  manifest/capabilities, host version and logs.

Proposed response targets (owner approval pending): acknowledge private support
requests within 2 business days and triage within 5 business days. These are
working targets, not an SLA commitment, until the owner records sign-off.
