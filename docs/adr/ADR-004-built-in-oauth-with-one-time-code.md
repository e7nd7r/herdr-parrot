---
title: "ADR-004: Authenticate clients with a built-in OAuth server approved by a one-time code"
date: 2026-12-22
status: proposed          # proposed while its PR is open; accepted at merge, then never changed
design: DES-002           # the design that made this decision
supersedes: [ADR-001]     # earlier ADRs this one replaces
---

# ADR-004: Authenticate clients with a built-in OAuth server approved by a one-time code

## Context

ADR-001 chose a static bearer token. Since then: claude.ai connectors may not
send static headers, and a `401` can make Claude Code start OAuth discovery
on its own. The MCP specification (2026-07-28) defines OAuth 2.1 as the
standard: Protected Resource Metadata, audience-bound tokens, PKCE, and
pre-registration or Client ID Metadata Documents for clients (Dynamic Client
Registration is deprecated). There is still one user, and Parrot is still the
only gate in front of Herdr's unauthenticated socket.

## Options considered

- **Keep the static token** — simplest, but the Claude app may not be able to
  send it.
- **Static token and OAuth side by side** — every client works, but two auth
  paths to secure and revoke.
- **External identity provider** — mature OAuth, but an outside account and
  dependency for one user.
- **Built-in authorization server with one pre-registered client, sign-in
  approved by a one-time code from the laptop's terminal** — standard for
  clients, no outside dependency, a small surface because there is one client
  and no accounts.

## Decision

Parrot runs its own minimal OAuth 2.1 authorization server and drops the
static token. One client is pre-registered; its ID and hashed secret live in
`credentials`, and only the Claude app's callback URLs may receive a code.
`/authorize` never approves on its own: it asks for a single-use code, valid
about 5 minutes, that `herdr-parrot auth code` prints on the laptop. Access
tokens are short-lived, HMAC-signed and audience-bound, so they are never
stored; refresh tokens are stored only as hashes and rotate on use.
`herdr-parrot auth revoke` deletes the refresh tokens and rotates the signing
key, which logs everyone out; it replaces `rotate-token`.

## Consequences

- The Claude app connects through standard MCP OAuth discovery.
- Signing in needs physical access to the laptop's terminal, once per client
  session lifetime (30-day refresh tokens).
- Parrot now contains an authorization server; its endpoints are part of the
  attack surface and are tested as such.
- Clients other than the Claude app need their callback URL allowed first;
  Claude Code's localhost callback is not yet allowed.
- Revisit if more clients or users are needed (Client ID Metadata Documents),
  or if an external identity provider becomes worth its cost.
