# Security Policy

Automata repositories are **private** during pre-production. Do not disclose
security defects publicly, open public issues for exploitable defects, or
publish source, packages, release assets or mirrors without owner approval.

## Reporting a vulnerability

Use GitHub private vulnerability reporting for this repository when enabled, or
contact the owner through the private organization channel. Never put credential
values, tokens, session data or personal data in a report. Include:

- affected repository, version/commit and component (daemon, web, TUI, GUI,
  protocol, plugin host, sandbox, permissions, MCP/REPL-Tool, import/export);
- reproduction steps, environment and attack prerequisites;
- impact, whether the issue is local or remote, and any known mitigation;
- optionally a redacted diagnostics bundle from <code>automata support --root
  &lt;dir&gt; --out &lt;new-dir&gt; --json</code>.

## Scope and guarantees

Security boundaries include local socket peer-UID checks, remote TLS/token
authentication, permission broker and kernel sandbox, plugin capability and
signature/revocation checks, workspace isolation, command/hook confinement,
secret redaction, secure archive/share export and supply-chain gates. A claim
the code and tests cannot support is a defect.

## Proposed response targets (owner approval pending)

- acknowledgement: 2 business days;
- initial triage/severity: 5 business days;
- critical/high remediation or mitigation plan target: 7 days after triage;
- coordinated disclosure only after owner approval; no public advisory is
  published while repositories remain private.

These targets are maintainer working targets until the owner records explicit
support/SLA sign-off. Reports are handled privately and tracked through
remediation and regression tests.

## Safe harbor

Good-faith research that stays within the private test workspace, avoids data
exfiltration or service disruption, does not access other users' data, and
reports findings privately under this policy will not be pursued as a policy
violation. Do not test third-party systems or public services.
