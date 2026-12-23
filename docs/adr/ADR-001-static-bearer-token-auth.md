---
title: "ADR-001: Authenticate clients with a static bearer token, not OAuth"
date: 2026-12-14
status: proposed          # proposed while its PR is open; accepted at merge, then never changed
design: DES-001           # the design that made this decision
supersedes: []            # earlier ADRs this one replaces
---

# ADR-001: Authenticate clients with a static bearer token, not OAuth

## Context

Herdr Parrot exposes an MCP endpoint on public HTTPS so that the Claude app
(through a custom connector, called from Anthropic's servers) and Claude Code
can reach it. Behind it is Herdr's socket, which has no authentication: anyone
who reaches the endpoint can read agents' screens and type into them, which
means running commands on the laptop. Parrot is therefore the only gate
(PRD-001 NFR-01, US-05 AC-3).

There is one user and two clients. Both clients can send a fixed
`Authorization` header: Claude Code through `headers` in its MCP config
(with `${VAR}` expansion), and claude.ai custom connectors through the
`static_headers` auth type, available on every plan
([connector authentication](https://claude.com/docs/connectors/building/authentication),
[Claude Code MCP](https://code.claude.com/docs/en/mcp.md)). The MCP
specification's standard mechanism is OAuth 2.1, which needs an
authorization server.

## Options considered

- **Static bearer token** — generated on first run, sent as
  `Authorization: Bearer <token>`. Simplest to build and set up; the token
  does not expire, so a leaked token works until it is rotated.
- **OAuth 2.1 with a hosted identity provider** (Auth0, WorkOS, Clerk…) —
  short-lived tokens and per-client revocation, but an outside dependency the
  agents rely on, its configuration and redirect URLs, and possibly a bill.
- **OAuth 2.1 with an authorization server built into Parrot** — no outside
  dependency, but login, PKCE, client registration, token issuance and refresh
  rotation are a large, easily mis-built surface in the component that guards
  the agents.
- **No authentication, relying on an unguessable URL or network-level
  controls** — rejected outright: a URL is not a credential, and connector
  traffic comes from Anthropic's servers, not from a network the user controls.

## Decision

Clients authenticate with a single static bearer token. `herdr-parrot init`
generates it from a cryptographically secure source, prints it once for the
user to paste into each client, and stores it in Parrot's configuration folder
(`~/.config/herdr-parrot/credentials`, separate from the versionable
`config.toml`) with owner-only permissions, written atomically — never in the
repository. The server refuses to start without it and compares the presented
token in constant time. `herdr-parrot rotate-token` replaces it, and the old
token stops working at once. OAuth is not built: for one user on two clients its
benefits (short-lived tokens, per-client revocation, multiple identities) do
not pay for an authorization server.

## Consequences

- Setup is one value pasted into each client; no third-party account.
- The token sits in a file on the laptop, readable by the user's account. Any
  process running as the user can read it — the same processes that can
  already reach Herdr's unauthenticated socket directly, so the file adds no
  new exposure on the laptop itself.
- A leaked token grants full access until rotated. The rest of NFR-01 carries
  that risk: HTTPS only, the token never logged or returned by a tool, and
  rotation in under 5 minutes.
- Both clients share one token, so rotating it means re-adding the claude.ai
  connector (its auth cannot be edited) and updating Claude Code's variable.
- Clients that cannot send a custom header (ChatGPT connectors, as of this
  writing) cannot connect.
- Revisit, with a superseding ADR, if Parrot gains a second user, needs
  per-client revocation, or is published in a connector directory.
