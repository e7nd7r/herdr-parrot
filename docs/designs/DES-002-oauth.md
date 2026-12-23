---
title: "DES-002: OAuth — sign in the Claude app's connector with a one-time code"
date: 2026-12-22
status: draft             # draft -> approved -> implemented (then never edited)
iteration: 1              # bumped on each re-approval before implementation
author: Esteban Dorador
tags: [design, herdr-parrot, auth, oauth, security]
priority: high
trackId: docs/tracker.md#epic-001-voice-control-for-herdr-agents
prd: PRD-001
serves: [US-08, NFR-01]
feature: EPIC001-F8
cards: []                 # tracked in docs/tracker.md
adrs: [ADR-004]
related_adrs: [ADR-001, ADR-002]
related_designs: [DES-001]
supersedes: []
changelog:
  - 2026-12-22 (v1): Initial draft, from review round 1 of DES-001
---

# DES-002: OAuth — sign in the Claude app's connector with a one-time code

## Overview

DES-001 guards `/mcp` with one static bearer token. claude.ai connectors may
not send static headers, and a `401` can push Claude Code into OAuth discovery
anyway. This design builds a minimal OAuth 2.1 authorization server into
Parrot, on top of the foundation, and replaces the static token: one
pre-registered client, sign-in approved with a one-time code printed in the
laptop's terminal, short-lived signed access tokens and hashed, rotating
refresh tokens. It removes `rotate-token`; `herdr-parrot auth revoke` logs
everyone out.

## Goals

1. The Claude app's custom connector signs in through standard MCP OAuth
   discovery, with no static header (US-08 AC-1).
2. Sign-in is never approved without a one-time code from the laptop's
   terminal, valid once and for about 5 minutes (US-08 AC-2).
3. No usable secret is stored in plain form except the signing key and what
   `credentials` must hold to verify; access tokens are not stored at all
   (NFR-01 AC-3).
4. `auth revoke` cuts off every client at once (US-08 AC-3, NFR-01 AC-4).

## Non-Goals

- Dynamic Client Registration and Client ID Metadata Documents: one
  pre-registered client only.
- More than one user, user accounts, passwords, consent screens.
- An external identity provider.
- Scopes beyond all-or-nothing access to `/mcp`.

---

## Problem Analysis

- The MCP specification (2026-07-28) requires a protected server to publish
  OAuth Protected Resource Metadata (RFC 9728), to answer `401` for missing,
  invalid or expired tokens, and to accept only tokens issued for itself
  (RFC 8707 audience). Clients send `resource` on authorization and token
  requests, use PKCE, and choose a registration method: pre-registration,
  Client ID Metadata Documents, or the now-deprecated Dynamic Client
  Registration.
- claude.ai connectors accept a pre-registered OAuth client ID and secret in
  the connector's advanced settings and redirect to
  `https://claude.ai/api/mcp/auth_callback` or
  `https://claude.com/api/mcp/auth_callback`.
- rmcp's `simple_auth_streamhttp` example only checks a token. The OAuth
  routes are ours to build on axum.
- DES-001 already provides the `credentials` file (0600, atomic writes), the
  per-request read of it, and the `allowed_hosts` list.

---

## Architecture Patterns Analysis

### Keep the static bearer token next to OAuth
> **DISCARDED**: two auth paths to secure. OAuth replaces it. → ADR-004

### External identity provider (Auth0, WorkOS…)
> **DISCARDED**: an outside dependency and account for one user. → ADR-004

### Dynamic Client Registration or Client ID Metadata Documents
> **DISCARDED for now**: DCR is deprecated by the current MCP specification;
> CIMD needs an outbound HTTPS fetch with SSRF care. One pre-registered client
> covers the Claude app.

### Built-in authorization server, pre-registered client, one-time code (CHOSEN)
→ ADR-004

---

## Chosen Approach

```
 Claude app connector                      herdr-parrot serve
 ────────────────────                      ──────────────────
 POST /mcp (no token) ───────────────────▶ 401 WWW-Authenticate: Bearer resource_metadata="…"
 GET /.well-known/oauth-protected-resource/mcp ─▶ resource, authorization_servers
 GET /.well-known/oauth-authorization-server ───▶ endpoints, S256, no registration
 browser: GET /authorize?client_id&redirect_uri&state&code_challenge&resource
                                           ◀── page: "enter the code from `herdr-parrot auth code`"
          (user, on the laptop: herdr-parrot auth code → prints 8 characters)
 browser: POST /authorize  code=…          ──▶ checks the one-time code → 302 redirect_uri?code&state
 POST /token grant=authorization_code + PKCE verifier + client secret
                                           ◀── access token (HMAC, 1 h) + refresh token (30 d)
 POST /mcp Authorization: Bearer <access>  ──▶ verified by signature, expiry, audience
 POST /token grant=refresh_token           ◀── new access token + new refresh token (old one dies)
```

Trade-offs accepted: Parrot now holds an authorization server; a leaked
refresh token works until it is used by someone else, expires, or `auth
revoke` runs.

---

## Components

### `oauth` (module)
The authorization server: the two metadata documents, `/authorize` (page and
code check), `/token` (both grants), and access-token signing and checking.

### `auth` (changed)
The `/mcp` middleware from DES-001 now verifies access tokens instead of
comparing a static token. A missing, malformed, expired, wrongly signed or
wrong-audience token gets `401` with `WWW-Authenticate: Bearer
resource_metadata="https://<host>/.well-known/oauth-protected-resource/mcp"`.
It still re-reads `credentials` on each request, so a rotated signing key
takes effect at once, and an empty or unreadable `credentials` still rejects
every request.

### `cli` (changed)
- `init` creates `credentials` with a signing key and the client, and prints
  the client ID and secret once, for the connector's advanced settings.
- `auth code` creates a one-time sign-in code and prints it.
- `auth client` replaces the client secret (and prints the new one).
- `auth revoke` deletes every refresh token and rotates the signing key.
- `rotate-token` is removed.

### `config` (changed)
The `credentials` schema below; every write stays atomic.

---

## Contracts

### `credentials`

```toml
# ~/.config/herdr-parrot/credentials — 0600, written atomically
signing_key = "<64 hex: 32 random bytes>"     # HMAC-SHA256 key for access tokens

[client]
id = "<32 hex>"
secret_sha256 = "<64 hex>"                    # the secret itself is printed once, never stored

[sign_in_code]                                # present only while a code is pending
sha256 = "<64 hex>"
expires_at = 1798000000                       # Unix seconds; 5 minutes after `auth code`
failed_attempts = 0

[[refresh_tokens]]
sha256 = "<64 hex>"
expires_at = 1800592000                       # 30 days after issue
```

### Discovery

Unauthenticated, `GET` only, served for every host in `allowed_hosts`; `<host>`
is the request's `Host`.

- `/.well-known/oauth-protected-resource/mcp` and
  `/.well-known/oauth-protected-resource`:
  `{"resource":"https://<host>/mcp","authorization_servers":["https://<host>"],"bearer_methods_supported":["header"]}`
- `/.well-known/oauth-authorization-server`:
  `{"issuer":"https://<host>","authorization_endpoint":"https://<host>/authorize","token_endpoint":"https://<host>/token","response_types_supported":["code"],"grant_types_supported":["authorization_code","refresh_token"],"code_challenge_methods_supported":["S256"],"token_endpoint_auth_methods_supported":["client_secret_basic","client_secret_post"]}`
  — no `registration_endpoint`.

### `/authorize`

- `GET` requires `response_type=code`, the registered `client_id`, a
  `redirect_uri` exactly equal to one of
  `https://claude.ai/api/mcp/auth_callback` or
  `https://claude.com/api/mcp/auth_callback`, `code_challenge` with
  `code_challenge_method=S256`, `state`, and `resource` equal to
  `https://<host>/mcp`. Anything wrong with `client_id` or `redirect_uri`
  gets an error page and **no redirect**; other errors redirect with
  `error=invalid_request`. A valid request shows a page asking for the code
  from `herdr-parrot auth code`. It never approves on its own.
- `POST` carries the same parameters plus `code`. The code is checked in
  constant time against `sign_in_code.sha256` and its expiry. On success the
  pending code is deleted (single use) and the browser is redirected to
  `redirect_uri?code=<authorization code>&state=<state>`. Each failure
  increments `failed_attempts`; at 5 the pending code is deleted.
- Authorization codes: 32 random bytes, kept in memory only, single use,
  valid 60 seconds, bound to `client_id`, `redirect_uri`, `code_challenge` and
  `resource`. A restart loses them, which only means signing in again.

### `/token`

Client authentication by `client_secret_basic` or `client_secret_post`, checked
by comparing SHA-256 hashes in constant time.

- `grant_type=authorization_code`: requires `code`, `redirect_uri`,
  `code_verifier` (S256 of it must equal the stored challenge) and `resource`
  equal to the one bound to the code.
- `grant_type=refresh_token`: requires `refresh_token` and `resource`. The
  presented token's hash must be in `refresh_tokens` and unexpired; it is
  removed and a new one stored in the same atomic write (rotation).
- Success: `{"access_token":"…","token_type":"Bearer","expires_in":3600,"refresh_token":"…"}`.
  Errors follow OAuth 2.1 (`invalid_grant`, `invalid_client`,
  `invalid_request`), `400` or `401`, never with detail about which check
  failed.

### Access tokens

`base64url(payload) "." base64url(HMAC-SHA256(signing_key, base64url(payload)))`,
payload `{"aud":"https://<host>/mcp","exp":<unix>,"iat":<unix>}`. Valid when
the signature matches in constant time, `exp` is in the future, and `aud`
equals `https://<request Host>/mcp`. Not stored anywhere.

### Spoken and logged

Never logged: authorization codes, sign-in codes, client secrets, access or
refresh tokens, `Authorization` headers. One line per OAuth request: path,
outcome (`issued`, `refused`), duration.

---

## Dependencies

Verified on crates.io on 2026-12-22, added to DES-001's list; anything else
is an escalation.

| Crate | Version | For |
|-------|---------|-----|
| `hmac` | 0.13.0 | access-token signatures |
| `sha2` | 0.11.3 | SHA-256 for PKCE, hashed secrets and tokens, HMAC |
| `base64` | 0.23.1 | base64url for tokens and PKCE |
| `getrandom`, `subtle` | as in DES-001 | random values, constant-time comparison |

---

## Usage Examples

```sh
herdr-parrot init                 # prints the client ID and secret once
herdr-parrot serve
# Claude app: Settings → Connectors → Add custom connector →
#   URL https://laptop.example.ts.net/mcp, Advanced: client ID and secret
herdr-parrot auth code            # when the sign-in page asks: prints e.g. K7Q2-M9XD
herdr-parrot auth revoke          # lost phone: every client must sign in again
```

---

## File Structure

```
src/oauth/
  mod.rs        # routes
  metadata.rs   # the two discovery documents
  authorize.rs  # page, one-time code check, authorization codes
  token.rs      # both grants, client authentication, refresh rotation
  access.rs     # access-token sign and verify
tests/
  oauth_flow.rs # end to end against the in-process app
```

---

## Feature

- **Card**: EPIC001-F8 (tracked in `docs/tracker.md`)
- **What it delivers**: OAuth sign-in for the Claude app's connector,
  replacing DES-001's static token.
- **Serves**: PRD-001/US-08, PRD-001/NFR-01 (AC-1, AC-3, AC-4 under OAuth)
- **Depends on**: EPIC001-F1 (HTTP app, `credentials`, `allowed_hosts`).
- **Acceptance**:
  - [ ] The Claude app connector, configured with the client ID and secret,
    completes sign-in with a code from `auth code` and then calls
    `parrot_status`.
  - [ ] `/authorize` never redirects with a code without a valid one-time
    code; a used, expired or fifth-wrong code is refused.
  - [ ] `/mcp` accepts only unexpired access tokens signed with the current
    key and issued for its own URL; others get `401` with
    `resource_metadata`.
  - [ ] A refresh token works once; `auth revoke` makes every access and
    refresh token fail immediately.
  - [ ] No token, code or secret appears in logs, at `RUST_LOG=trace`.

### Tasks

#### T1: Discovery and access tokens
- **What it delivers**: the metadata routes, access-token sign and verify, and
  the changed `auth` middleware.
- **Design sections**: Contracts → Discovery, Access tokens; Components → auth.
- **Acceptance**: tests cover a valid token, an expired one, a wrong
  signature, a wrong audience and a rotated key; the `401` carries
  `resource_metadata`.

#### T2: `/authorize` and the one-time code
- **What it delivers**: `auth code`, the sign-in page, the code check and
  authorization codes.
- **Design sections**: Contracts → `credentials`, `/authorize`.
- **Acceptance**: tests cover an unknown client or redirect URI (no
  redirect), a missing PKCE challenge, a wrong, expired, reused and
  fifth-wrong code, and a successful redirect with `state`.

#### T3: `/token`, refresh rotation and revocation
- **What it delivers**: both grants, client authentication, `init`'s client,
  `auth client`, `auth revoke`; `rotate-token` removed.
- **Design sections**: Contracts → `/token`, `credentials`; Components → cli.
- **Acceptance**: tests cover a wrong verifier, a wrong secret, a reused
  authorization code, refresh rotation (the old token fails), and revocation;
  an end-to-end test runs the whole flow in process.

---

## Decisions

| Question | Decided | Why |
|----------|---------|-----|
| How do clients authenticate? | Built-in OAuth 2.1, replacing the static token | claude.ai connectors may not send static headers; one auth path. → ADR-004 |
| How do clients register? | One pre-registered client; ID and hashed secret in `credentials` | DCR is deprecated; CIMD needs outbound fetches. |
| Allowed redirect URIs? | `https://claude.ai/api/mcp/auth_callback`, `https://claude.com/api/mcp/auth_callback`, exact match | The Claude app's callbacks; nothing else may receive a code. |
| How is sign-in approved? | A one-time code from `herdr-parrot auth code`, single use, 5 minutes, 5 attempts | Only someone at the laptop can approve; no auto-approval. |
| Access tokens? | HMAC-SHA256 signed, 1 hour, audience-bound, not stored | Nothing to steal from disk; the spec requires audience checks. |
| Refresh tokens? | 30 days, stored as SHA-256, rotated on every use | Rotation limits a stolen token to one use; hashes are useless if read. |
| How is everyone logged out? | `auth revoke`: delete refresh tokens, rotate the signing key | Replaces `rotate-token`; takes effect on the next request. |
| Client secret storage? | SHA-256 hash only; printed once | Same rule as refresh tokens. |

## Open Questions

- Claude Code's OAuth callback is a `localhost` URI, which is not in the
  allowed list. Once the static token is gone, how does Claude Code connect:
  add its loopback callback, or another way?
- Whether to add Client ID Metadata Documents later, once Claude clients'
  support for them is confirmed.

---

## References

- [MCP authorization (2026-07-28)](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization)
- [RFC 9728: OAuth Protected Resource Metadata](https://datatracker.ietf.org/doc/html/rfc9728)
- [RFC 8414: Authorization Server Metadata](https://datatracker.ietf.org/doc/html/rfc8414)
- [RFC 8707: Resource Indicators](https://www.rfc-editor.org/rfc/rfc8707.html)
- [OAuth 2.1 draft](https://datatracker.ietf.org/doc/html/draft-ietf-oauth-v2-1-13)
- [Claude connector authentication](https://claude.com/docs/connectors/building/authentication)

## Related Documents

- [PRD-001](../prds/PRD-001-voice-control-for-herdr-agents.md)
- [DES-001: Foundation](DES-001-foundation.md)
- [ADR-001: static bearer token](../adr/ADR-001-static-bearer-token-auth.md)
- [ADR-004: built-in OAuth](../adr/ADR-004-built-in-oauth-with-one-time-code.md)
- [Tracker](../tracker.md)
