---
title: "ADR-001: Authenticate clients with a static bearer token, not OAuth"
date: 2026-12-14
status: superseded        # by ADR-004; the static token stays in force for the first implementation iteration
superseded_by: ADR-004    # OAuth replaces the static token in the second implementation iteration
design: DES-001           # the design that made this decision
supersedes: []            # earlier ADRs this one replaces
---

# ADR-001: Authenticate clients with a static bearer token, not OAuth

> **Superseded by ADR-004.** The static bearer token stays in force for the
> first implementation iteration (DES-001); built-in OAuth (ADR-004, DES-002)
> replaces it in the second iteration.

## Context

Herdr Parrot exposes an MCP endpoint on public HTTPS so that the Claude app
(through a custom connector, called from Anthropic's servers) and Claude Code
can reach it. Behind it is Herdr's socket, which has no authentication: anyone
who reaches the endpoint can read agents' screens and type into them, which
means running commands on the laptop. Parrot is therefore the only gate
(PRD-001 NFR-01, US-05 AC-3).

There is one user and two clients. Claude Code can send a fixed
`Authorization` header through `headers` in its MCP config
([Claude Code MCP](https://code.claude.com/docs/en/mcp.md)). For claude.ai
custom connectors, the documentation and practice disagree (checked
2026-12-23):

- [Connector authentication](https://claude.com/docs/connectors/building/authentication)
  lists a `static_headers` auth type ("Fixed credential (API key or bearer
  token) sent as a request header") for custom connectors on Free, Pro, Max,
  Ultra, Team and Enterprise; on Team and Enterprise an Owner adds the
  connector and enters the credential for everyone. The page does not call it
  beta.
- Users report the header field not being available:
  [anthropics/claude-ai-mcp#10](https://github.com/anthropics/claude-ai-mcp/issues/10)
  ("Support custom headers for connectors", open, the tracking issue for
  duplicates) and
  [anthropics/claude-code#88704](https://github.com/anthropics/claude-code/issues/88704)
  (custom connectors "currently OAuth-only", closed).

So the static token is dependable for Claude Code, but not guaranteed for
claude.ai. The MCP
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
- Clients that cannot send a custom header cannot connect: ChatGPT
  connectors, and possibly claude.ai connectors where the header field is not
  offered (see Context). That gap is what ADR-004 closes.
- Revisit, with a superseding ADR, if Parrot gains a second user, needs
  per-client revocation, or is published in a connector directory.
