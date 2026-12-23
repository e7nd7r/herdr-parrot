---
title: "ADR-004: Authenticate clients with a built-in OAuth server approved by a one-time code"
date: 2026-12-22
status: accepted          # accepted at merge, then never changed
design: DES-002           # the design that made this decision
supersedes: [ADR-001]     # earlier ADRs this one replaces
---

# ADR-004: Authenticate clients with a built-in OAuth server approved by a one-time code

## Context

ADR-001 chose a static bearer token for the first implementation iteration.
Claude Code can send it. For claude.ai custom connectors, checked on
2026-12-23:

- [Claude's connector docs](https://claude.com/docs/connectors/building/authentication)
  list a `static_headers` auth type for custom connectors on all plans, but
  users report the header field missing:
  [anthropics/claude-ai-mcp#10](https://github.com/anthropics/claude-ai-mcp/issues/10)
  (open, tracking issue) and
  [anthropics/claude-code#88704](https://github.com/anthropics/claude-code/issues/88704)
  (closed). A static token is therefore not guaranteed for the Claude app.
- The same docs list "OAuth 2.0 with Client ID Metadata Document" as
  supported by default, selected when the authorization server advertises
  `client_id_metadata_document_supported` and the `none` token endpoint auth
  method. Manually entered OAuth client credentials need Anthropic's approval.

The MCP specification (2026-07-28) defines OAuth 2.1 as the standard:
Protected Resource Metadata, audience-bound tokens, PKCE, and Client ID
Metadata Documents for registration (Dynamic Client Registration is
deprecated). There is still one user, and Parrot is still the only gate in
front of Herdr's unauthenticated socket.

## Options considered

- **Keep the static token** — simplest, but not guaranteed on claude.ai.
- **Static token and OAuth side by side** — two auth paths to secure and
  revoke.
- **External identity provider** — mature OAuth, but an outside account and
  dependency for one user.
- **Built-in authorization server with a pre-registered client** — needs
  Anthropic's approval for claude.ai connectors.
- **Built-in authorization server with CIMD clients, sign-in approved by a
  one-time code from the laptop's terminal** — supported by default by Claude
  clients, no outside dependency, a small surface because there are no
  accounts.

## Decision

In the second implementation iteration, Parrot runs its own minimal OAuth 2.1
authorization server and drops the static token. Clients identify themselves
with Client ID Metadata Documents, fetched over hardened outbound HTTPS from
an allowlist of client hosts, and authenticate as public clients. `/authorize`
never approves on its own: it asks for a single-use code, valid 5 minutes,
that `herdr-parrot auth code` obtains from the running server. Access tokens
are short-lived, HMAC-signed and bound to Parrot's configured public URL, so
they are never stored; refresh tokens are stored only as hashes and rotate in
families, with reuse revoking the family. The signing key and the
refresh-token state live in two 0600 files, `signing.key` and `tokens.json`,
which replace the static token's `credentials` file. `herdr-parrot auth revoke` deletes
the refresh tokens and rotates the signing key, which logs everyone out.

## Consequences

- The Claude app and Claude Code connect through standard MCP OAuth discovery,
  with no secret to paste.
- Signing in needs access to the laptop's terminal, about once per 30-day
  refresh lifetime.
- Parrot now contains an authorization server and an outbound HTTP client;
  both are attack surface and are tested as such (SSRF limits included).
- Moving from the first iteration means running `herdr-parrot init --force`
  once.
- Revisit if a Claude client stops supporting CIMD, if more users are needed,
  or if an external identity provider becomes worth its cost.
