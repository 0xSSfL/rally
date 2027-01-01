# Security policy

## Reporting a vulnerability

Please report vulnerabilities **privately** through GitHub's private
vulnerability reporting for this repository:
**Security tab → Report a vulnerability**
(<https://github.com/0xSSfL/rally/security/advisories/new>).

Do not open a public issue, discussion, or pull request for a security
problem, and do not include exploit details in public places before a fix
is released.

Include, as far as you can:

- a description of the issue and its impact;
- steps to reproduce, or a proof of concept;
- the affected version or commit and your operating system;
- any suggested fix or mitigation.

We will acknowledge the report, investigate, and coordinate a fix and a
disclosure timeline with you. Please give us a reasonable chance to fix
the issue before disclosing it publicly.

## Supported versions

Rally is pre-release. Until the first packaged release, only the latest
`main` is supported. After releases begin, security fixes target the
latest release; older releases may not receive backports.

| Version | Supported |
|---|---|
| `main` (latest) | ✅ |
| Latest release (once published) | ✅ |
| Older releases | ❌ |

## Scope

Reports about the following are especially welcome:

- sandbox escapes or ways for agent-run commands to read/write outside the
  workspace or reach the network without approval;
- credential leakage (provider keys, OAuth tokens, pairing codes) through
  logs, transcripts, the API, or the browser tools;
- authentication or pairing bypasses in `rally serve`, the desktop GUI,
  phone pairing, or the fleet relay;
- remote code execution through skills, plugins, MCP servers, or
  repository content (for example a cloned project's config);
- path traversal or arbitrary file read/write through the HTTP API.

Out of scope: issues that require an already-compromised machine or
account, social engineering, and vulnerabilities in third-party providers
or models themselves (report those to the provider).

## Safe harbour

Good-faith security research on your own installation is welcome. Do not
access other people's data, degrade shared services, or test against
infrastructure you do not own.
