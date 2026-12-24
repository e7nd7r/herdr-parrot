---
title: "DES-002: OAuth — sign in Claude clients with a one-time code"
date: 2026-12-22
status: approved          # draft -> approved -> implemented (then never edited)
iteration: 1              # bumped on each re-approval before implementation
author: Esteban Dorador
tags: [design, herdr-parrot, auth, oauth, security]
priority: high
trackId: docs/tracker.md#epic001-f8-tasks
prd: PRD-001
serves: [US-08, US-05, NFR-01]  # US-05 AC-1 and AC-2 under OAuth; NFR-01 AC-1, AC-3, AC-4
feature: EPIC001-F8
cards: []                 # tracked in docs/tracker.md
adrs: [ADR-004]
related_adrs: [ADR-001, ADR-002]
related_designs: [DES-001]
supersedes: []
changelog:
  - 2026-12-22 (v1): Initial draft from review round 1 of DES-001; revised in review round 2 (CIMD instead of a pre-registered client, loopback redirects, public_url, single writer, refresh families); final pass (Claude Code's CIMD confirmed, redirect host and loopback warning on the consent page)
  - 2026-12-23 (v1): OAuth state split by content: `signing.key` and `tokens.json` replace `credentials`, lock renamed `state.lock`
  - 2026-12-23 (v1): Startup checks clarified during implementation: the folder is refused for any group or other permission bit instead of "not 0700", since stricter modes expose nothing (a write that fails for lack of owner permission says so); the hint is `init --force` when either state file exists, since plain `init` refuses then
  - 2026-12-23 (v1): Abuse limits tightened after code review: an IPv6 /64 counts as one address, `GET /authorize` is limited, limiters and concurrent fetches are capped, and failed fetches are remembered for 1 minute
  - 2026-12-23 (v1): Second code review: a full limiter forgets the address with the oldest last request instead of refusing new ones; expired refresh tokens are dropped on every write, and a rotated token presented after it expires gets `invalid_grant` without revoking its family
  - 2026-12-23 (v1): Client address logging: at `debug`, `/authorize` requests also log the derived client address, to show whether the tunnel passes it on
---

# DES-002: OAuth — sign in Claude clients with a one-time code

## Overview

DES-001 guards `/mcp` with one static bearer token. Claude Code can send it,
but claude.ai connectors may not offer a header field (ADR-001). This design,
the second implementation iteration, builds a minimal OAuth 2.1 authorization
server into Parrot and removes the static token: clients identify themselves
with a Client ID Metadata Document (CIMD), sign-in is approved with a one-time
code printed in the laptop's terminal, access tokens are short-lived and
signed, and refresh tokens are hashed and rotate in families.
`herdr-parrot auth revoke` logs everyone out.

## Goals

1. The Claude app's custom connector and Claude Code sign in through standard
   MCP OAuth discovery, with no static header and no pre-registration (US-08
   AC-1, US-05 AC-1 and AC-2).
2. Sign-in is never approved without a one-time code from the laptop's
   terminal, valid once and for 5 minutes (US-08 AC-2).
3. Nothing usable is stored in plain form except the signing key; access
   tokens are not stored at all (NFR-01 AC-3).
4. `auth revoke` cuts off every client at once, and a stolen refresh token is
   detected on reuse (US-08 AC-3, NFR-01 AC-4).

## Non-Goals

- Pre-registered clients and Dynamic Client Registration.
- More than one user, user accounts, passwords, consent screens.
- An external identity provider.
- Scopes beyond all-or-nothing access to `/mcp`.

---

## Problem Analysis

- The MCP specification (2026-07-28) requires a protected server to publish
  OAuth Protected Resource Metadata (RFC 9728), to answer `401` for missing,
  invalid or expired tokens, and to accept only tokens issued for itself
  (RFC 8707 audience). Clients send `resource`, use PKCE, and register by
  pre-registration, Client ID Metadata Documents, or the now-deprecated
  Dynamic Client Registration.
- [Claude's connector docs](https://claude.com/docs/connectors/building/authentication)
  (checked 2026-12-23): "OAuth 2.0 with Client ID Metadata Document" is
  supported by default. Claude selects CIMD only when the authorization server
  metadata advertises both `"client_id_metadata_document_supported": true` and
  `"none"` in `token_endpoint_auth_methods_supported` (Claude's CIMD client is
  a public client), and otherwise falls back to DCR. Manually entered OAuth
  client credentials need Anthropic's approval, so pre-registration is out.
- Client documents and callbacks ([Callback URLs](https://claude.com/docs/connectors/building/authentication#callback-urls)):
  - Hosted Claude apps use the CIMD
    `https://claude.ai/oauth/mcp-oauth-client-metadata` and redirect to
    `https://claude.ai/api/mcp/auth_callback`.
  - Claude Code uses its own CIMD,
    `https://claude.ai/oauth/claude-code-client-metadata`, which declares the
    loopback redirects `http://localhost/callback` and
    `http://127.0.0.1/callback`; the actual port varies (unless fixed with
    `--callback-port`) and the server ignores it when matching.
  - Both documents are on `claude.ai`, so the `oauth_client_hosts` default
    covers them.
  - Claude Code falls back to DCR only if either CIMD metadata value
    (`client_id_metadata_document_supported`, `"none"` in
    `token_endpoint_auth_methods_supported`) is missing; Parrot advertises
    both.
- rmcp's `simple_auth_streamhttp` example only checks a token; the OAuth
  routes are ours to build on axum.
- DES-001 provides the 0700 config folder, 0600 atomic writes, the
  ssh-style permission check, the host guard, `public_url` and `tokio::fs`
  reads. Its `credentials` file holds the static token, which F8 retires.

---

## Architecture Patterns Analysis

### Keep the static bearer token next to OAuth
> **DISCARDED**: two auth paths to secure. OAuth replaces it. → ADR-004

### External identity provider (Auth0, WorkOS…)
> **DISCARDED**: an outside dependency and account for one user. → ADR-004

### Pre-registered client (ID and secret)
> **DISCARDED**: manually entered credentials on claude.ai connectors need
> Anthropic's approval.

### Dynamic Client Registration
> **DISCARDED**: deprecated by the current MCP specification.

### Built-in authorization server, CIMD clients, one-time code (CHOSEN)
→ ADR-004

---

## Chosen Approach

```
 Claude client                                    herdr-parrot serve (public_url)
 ─────────────                                    ──────────────────
 POST /mcp (no token) ──────────────────────────▶ 401 WWW-Authenticate: Bearer resource_metadata="<public_url>/.well-known/oauth-protected-resource/mcp"
 GET /.well-known/oauth-protected-resource/mcp ─▶ resource, authorization_servers
 GET /.well-known/oauth-authorization-server ───▶ endpoints, S256, CIMD supported, auth method "none"
 browser: GET /authorize?client_id=<https URL>&redirect_uri&state&code_challenge&resource
                     Parrot fetches client_id (CIMD), checks redirect_uri against its redirect_uris
                                                  ◀── page: "<client> wants access to herdr-parrot at <public_url>"
          (user, on the laptop: herdr-parrot auth code → asks serve → prints 8 characters)
 browser: POST /authorize (all params again + code) ─▶ re-validated, code checked → 302 redirect_uri?code&state&iss
 POST /token grant=authorization_code + code_verifier ◀── access token (HMAC, 1 h) + refresh token (30 d)
 POST /mcp Authorization: Bearer <access> ──────▶ signature, iss, aud, expiry
 POST /token grant=refresh_token ◀── new pair; the old refresh token is marked rotated
```

Trade-offs accepted: Parrot holds an authorization server and makes outbound
HTTPS requests to fetch client metadata; a lost `/token` response forces a new
sign-in at the laptop (no grace window).

---

## Components

### `oauth` (module)
The authorization server: the two metadata documents, the CIMD fetcher,
`/authorize` (page and code check), `/token` (both grants), access-token
signing and checking, and the in-memory sign-in state.

### `auth` (changed)
The `/mcp` middleware now verifies access tokens instead of comparing a static
token. A missing, malformed, oversized, expired, wrongly signed, wrong-issuer
or wrong-audience token gets `401` with
`WWW-Authenticate: Bearer resource_metadata="<public_url>/.well-known/oauth-protected-resource/mcp"`.
It reads `signing.key` on each request with `tokio::fs`, so a rotated key
takes effect at once; an empty, malformed or unreadable `signing.key` rejects
every request.

### `control` (new)
A local-only Unix socket, `~/.config/herdr-parrot/control.sock` (0600, inside
the 0700 folder), on which a running `serve` accepts two commands from the
CLI: `sign-in-code` and `revoke`. It makes `serve` the single writer of
`signing.key` and `tokens.json` while it runs.

### `cli` (changed)
- `init` creates `signing.key` (a new random key) and an empty `tokens.json`,
  and refuses if either exists. `init --force` writes both fresh and deletes a
  leftover `credentials`, so an old static token does not linger on disk
  (the one-time move from the first iteration).
- `auth code` asks the running `serve` for a sign-in code over `control.sock`
  and prints it; without a running `serve` it says to start it.
- `auth revoke` empties `tokens.json` and rotates `signing.key`. It asks the
  running `serve` to do it over `control.sock`; without a running `serve` it
  takes `state.lock` and writes both files itself.
- `rotate-token` is removed.

---

## Contracts

### Settings (added to DES-001's `Settings`)

```rust
pub public_url: Option<String>,        // required by OAuth; https, host only, no path
pub oauth_client_hosts: Vec<String>,   // default ["claude.ai", "claude.com"]: allowed CIMD client_id hosts
```

`issuer`, `resource`, every endpoint URL in the metadata, and the expected
`iss` and `aud` of access tokens come from `public_url`, never from the `Host`
header. `serve` refuses to start without a valid `public_url`. The URL entered
in the Claude connector must be `<public_url>/mcp`.

### State files: `signing.key` and `tokens.json`

With CIMD there are no client credentials, so OAuth state is split by what it
holds. Both files live in `~/.config/herdr-parrot/` (0700), are 0600, and are
written with DES-001's atomic write.

```
# ~/.config/herdr-parrot/signing.key — HMAC-SHA256 key for access tokens
<64 hex: 32 random bytes>
```

Changes only on `init` and on `auth revoke` (which rotates it).

```json
// ~/.config/herdr-parrot/tokens.json — refresh-token state
{"refresh_tokens": [
  {"sha256": "<64 hex>",
   "family": "<32 hex>",               // one family per authorization-code grant
   "client_id": "https://claude.ai/…", // the CIMD URL it was issued to
   "expires_at": 1800592000,           // Unix seconds; 30 days after issue
   "rotated": false}                   // true once exchanged; kept until expiry for reuse detection
]}
```

Changes on every new sign-in, refresh rotation, family revocation, revoke and
startup prune. Every write also drops expired entries. No client secrets and
no sign-in code are stored anywhere: CIMD clients are public, and the sign-in
code exists only in `serve`'s memory.

**Single writer.** While `serve` runs it holds an exclusive lock on
`state.lock` (`std::fs::File::try_lock`, stable since Rust 1.89) for its
whole lifetime, and serializes every read-modify-write of `tokens.json`
(refresh rotation, family revocation, prune) and the key rotation in
`revoke` behind one `tokio::sync::Mutex`. CLI commands that change state try
the lock: if `serve` holds it they go through `control.sock`; if not, they
hold the lock while writing the files. Two writers never interleave, so a revoke cannot be undone
by a concurrent refresh.

**Startup.** `serve` refuses to start, naming the fix, when:
- `signing.key` and `tokens.json` are both missing: "run
  `herdr-parrot init`";
- one of them is missing, or either is malformed: "run
  `herdr-parrot init --force`", because plain `init` refuses when either file
  exists. Every client must then sign in again;
- either file or the folder has any group or other permission bit (DES-001's
  ssh-style rule). A stricter folder mode such as 0500 exposes nothing, so it
  is accepted here; writes then fail with an error that names the folder and
  says it needs owner write permission;
- a `credentials` file from the first iteration is still there: "run
  `herdr-parrot init --force`". This is checked before missing files.

Then it prunes expired entries from `tokens.json` and starts listening.
Nothing reads `credentials` or a static `token` any more, so a leftover
static token can never authenticate.

### Discovery

Unauthenticated, `GET` only, behind DES-001's host guard.

- `/.well-known/oauth-protected-resource/mcp` and
  `/.well-known/oauth-protected-resource`:
  `{"resource":"<public_url>/mcp","authorization_servers":["<public_url>"],"bearer_methods_supported":["header"]}`
- `/.well-known/oauth-authorization-server`:
  `{"issuer":"<public_url>","authorization_endpoint":"<public_url>/authorize","token_endpoint":"<public_url>/token","response_types_supported":["code"],"grant_types_supported":["authorization_code","refresh_token"],"code_challenge_methods_supported":["S256"],"token_endpoint_auth_methods_supported":["none"],"client_id_metadata_document_supported":true,"authorization_response_iss_parameter_supported":true}`
  — no `registration_endpoint`.

### Client ID Metadata Documents

A `client_id` is an HTTPS URL; the document at that URL describes the client.
Fetching it is an outbound request, hardened against SSRF:

- `client_id` must be `https://`, with a path, no userinfo, no fragment, and a
  host in `oauth_client_hosts`.
- One `reqwest` client: `https_only(true)`, `redirect(Policy::none())`,
  `no_proxy()`, 3 s timeout, and a custom `dns_resolver` that drops loopback,
  private (RFC 1918, ULA), link-local, CGNAT and unspecified addresses, so the
  connection goes only to a vetted public address.
- Body capped at 64 KB; the response must be `200` JSON.
- The document must contain `client_id` equal to the URL and a non-empty
  `redirect_uris`; `client_name` is optional and only ever shown HTML-escaped.
- At most 4 fetches run at once. A request waits up to 3 seconds for a slot,
  then gets an error page.
- Cached per URL in memory for its `Cache-Control: max-age`, at most 24 hours,
  default 1 hour. A failed fetch is remembered for 1 minute, so a failing URL
  is not requested again and again. Past 1,000 cache entries, new failures are
  not remembered.

### Redirect URIs

A `redirect_uri` is accepted only if it matches an entry of the client's
`redirect_uris` and Parrot's own rule:

- `https://claude.ai/api/mcp/auth_callback` and
  `https://claude.com/api/mcp/auth_callback`: exact string match.
- Loopback (RFC 8252 §7.3, §8.3): scheme `http`, host exactly `127.0.0.1`,
  `[::1]` or `localhost`, no userinfo, no fragment; the **port is ignored**
  when matching (Claude Code picks a free port), the path must match.
- Anything else is refused.

The authorization code stays bound to the exact `redirect_uri` sent to
`/authorize`, port included, and `/token` must receive the same value.

### `/authorize`

- `GET` requires `response_type=code` (otherwise `unsupported_response_type`),
  a CIMD `client_id`, an allowed `redirect_uri`, `code_challenge_method=S256`
  (`plain` refused), a `code_challenge` of exactly 43 base64url characters,
  `state`, and `resource` equal to `<public_url>/mcp`. A bad `client_id` or
  `redirect_uri` gets an error page and **no redirect**; other errors redirect
  with `error`, `state` and `iss`.
- A valid request shows a page naming who asks and for what: "‹client_name›
  (‹client_id host›) wants access to herdr-parrot at ‹public_url›", and a field
  for the code from `herdr-parrot auth code`. It never approves on its own.
- The page shows the `redirect_uri`'s host prominently ("the sign-in result
  goes to ‹host›"). When the redirect is loopback it adds a warning that the
  result goes to a program on this computer, and that any local process can
  listen on that port, so approve only if you just started the sign-in from
  Claude Code.
  The page is sent with `Content-Security-Policy: frame-ancestors 'none'`,
  `X-Frame-Options: DENY` and `Cache-Control: no-store`.
- `POST` carries every parameter again plus `code`, and **re-validates all of
  them from scratch** (client document, redirect URI, challenge format and
  method, resource, state); nothing from the `GET` is trusted.
- **Sign-in code.** `auth code` makes `serve` generate 8 characters from an
  unambiguous alphabet and keep, in memory, its SHA-256, its expiry (5
  minutes) and an attempt counter; a new code replaces the old one. A `POST`
  takes a `tokio::sync::Mutex` around check-and-increment, so parallel guesses
  are serialized and at most 5 are ever checked; at 5 failures the code is
  discarded. A correct code is compared in constant time and discarded on use.
- **Rate limit.** At most 5 `POST /authorize` per client address per 10
  minutes; beyond that, `429` without checking or counting the guess.
  `GET /authorize` has its own limit of 30, checked before any fetch. An IPv6
  /64 counts as one address, because one subscriber can use any address in it.
  Each limiter remembers at most 10,000 addresses; when full, it forgets the
  one whose last request is oldest. This does not weaken the protection against
  guessing, which comes from the 5-failure cap on the code whatever the
  address, while refusing new addresses would let anyone with enough of them
  lock the owner out of sign-in. The client IP is the right-most
  `X-Forwarded-For` entry when the TCP peer is loopback (the tunnel), otherwise
  the peer address. Someone who knows the URL can still burn a pending code
  from many addresses; that only costs the user a new `auth code`.
- On success the browser is redirected to
  `redirect_uri?code=<authorization code>&state=<state>&iss=<public_url>`.
- **Authorization codes**: 32 random bytes, in memory only, single use, valid
  60 seconds, bound to `client_id`, `redirect_uri`, `code_challenge` and
  `resource`. After redemption the record keeps the refresh-token family it
  produced until the code's expiry: a second redemption is refused with
  `invalid_grant` and **revokes that family**.

### `/token`

Public clients only (`token_endpoint_auth_method` `none`): no client secret;
`client_id` is sent in the body and must match the one bound to the code or
refresh token. Every response carries `Cache-Control: no-store`.

- `grant_type=authorization_code`: requires `code`, `client_id`,
  `redirect_uri` (identical to the one bound to the code), `resource`, and
  `code_verifier` of 43–128 characters from `[A-Za-z0-9-._~]`, whose S256 must
  equal the stored challenge. Issues a new family.
- `grant_type=refresh_token`: requires `refresh_token`, `client_id` and
  `resource`. Under `state.lock` and the mutex: an unexpired, unrotated entry is
  marked `rotated` and a new entry in the same family is added (one atomic
  write); an entry that is **already rotated** means the token was reused,
  so the **whole family is deleted** and the request fails with
  `invalid_grant`. A rotated token presented after it expires also gets
  `invalid_grant`, but its family is not revoked.
- Success: `{"access_token":"…","token_type":"Bearer","expires_in":3600,"refresh_token":"…"}`.
- Errors follow RFC 6749 §5.2 / OAuth 2.1: `invalid_request`, `invalid_grant`,
  `unsupported_grant_type`, `invalid_client` (unknown or mismatched
  `client_id`; `400`, since public clients never authenticate with an
  `Authorization` header). The body never says which check failed.

### Access tokens

`base64url(payload) "." base64url(HMAC-SHA256(signing_key, base64url(payload)))`
with payload
`{"iss":"<public_url>","aud":"<public_url>/mcp","client_id":"<CIMD URL>","iat":<unix>,"exp":<unix>}`.

Verification, in this order:
1. Reject anything over 4 KB or not of the form `part.part`.
2. Check the MAC over the received base64url payload bytes with
   `hmac::Mac::verify_slice` (constant time), **before** decoding or parsing
   the payload.
3. Decode and parse; require `iss` equal to `public_url` and `aud` equal to
   `<public_url>/mcp`.
4. Time: the same `serve` process issues and verifies, so there is no skew
   allowance: `exp` must be in the future and `iat` not in the future.

Tokens are never stored.

### Spoken and logged

Never logged: authorization codes, sign-in codes, access or refresh tokens,
`Authorization` headers, client documents. One line per OAuth request: path,
outcome (`issued`, `refused`, `rate-limited`), duration; one line per CIMD
fetch: host, outcome. At `debug`, each `/authorize` request also logs the
derived client address, the peer address and whether `X-Forwarded-For` was
present; never the header's other entries.

---

## Dependencies

Verified on crates.io on 2026-12-22 and 2026-12-23, added to DES-001's list;
anything else is an escalation.

| Crate | Version | For |
|-------|---------|-----|
| `hmac` | 0.13.0 | access-token signatures (`verify_slice`) |
| `sha2` | 0.11.3 | SHA-256 for PKCE, hashed tokens and codes, HMAC |
| `base64` | 0.23.1 | base64url for tokens and PKCE |
| `reqwest` | 0.13.5, `default-features = false`, features `rustls`, `json` | CIMD fetches with a custom DNS resolver |
| `getrandom`, `subtle` | as in DES-001 | random values, constant-time code comparison |

---

## Usage Examples

```sh
herdr-parrot init                 # creates signing.key and an empty tokens.json
# config.toml: public_url = "https://laptop.example.ts.net"
herdr-parrot serve
# Claude app: Settings → Connectors → Add custom connector → URL https://laptop.example.ts.net/mcp
# Claude Code: claude mcp add --transport http herdr-parrot https://laptop.example.ts.net/mcp
herdr-parrot auth code            # when the sign-in page asks: prints e.g. K7Q2-M9XD
herdr-parrot auth revoke          # lost phone: every client must sign in again
herdr-parrot init --force         # once, when moving from the static-token iteration: deletes credentials
```

---

## File Structure

```
src/oauth/
  mod.rs        # routes, shared state
  metadata.rs   # the two discovery documents
  cimd.rs       # client document fetch, SSRF-safe resolver, cache
  redirect.rs   # redirect URI rules
  authorize.rs  # page, sign-in code, rate limit, authorization codes
  token.rs      # both grants, refresh families
  access.rs     # access-token sign and verify
  state.rs      # signing.key and tokens.json: load, atomic write, state.lock, startup checks
src/control.rs  # control.sock server and client
tests/
  oauth_flow.rs # end to end against the in-process app, with a local CIMD stub
```

---

## Feature

- **Card**: EPIC001-F8 (tracked in `docs/tracker.md`)
- **What it delivers**: OAuth sign-in for Claude clients, replacing DES-001's
  static token.
- **Serves**: PRD-001/US-08, PRD-001/US-05 (AC-1, AC-2 under OAuth),
  PRD-001/NFR-01 (AC-1, AC-3, AC-4 under OAuth)
- **Depends on**: EPIC001-F1 (HTTP app, host guard, config folder and atomic
  writes, `public_url`).
- **Acceptance**:
  - [ ] The Claude app connector, given only `<public_url>/mcp`, completes
    sign-in with a code from `auth code` and then calls `parrot_status`.
  - [ ] Claude Code completes sign-in through a loopback redirect on a random
    port and then calls `parrot_status`.
  - [ ] `/authorize` never redirects with a code without a valid one-time
    code; a used, expired or sixth guess is refused, and 20 parallel wrong
    guesses check at most 5.
  - [ ] `/mcp` accepts only unexpired access tokens signed with the current
    key, with Parrot's `iss` and `aud`; others get `401` with
    `resource_metadata`.
  - [ ] A refresh token works once; presenting it again revokes its family;
    `auth revoke` makes every token fail immediately, even while a refresh
    runs concurrently.
  - [ ] A CIMD `client_id` on a host outside `oauth_client_hosts`, or one that
    resolves to a private address, is refused without a connection to it.
  - [ ] No token, code or secret appears in logs, at `RUST_LOG=trace`.

### Tasks

#### T1: Discovery, `public_url` and access tokens
- **What it delivers**: the metadata routes, access-token sign and verify, and
  the changed `auth` middleware.
- **Design sections**: Contracts → Settings, Discovery, Access tokens;
  Components → auth.
- **Acceptance**: tests cover a valid token, an oversized one, a bad MAC
  (rejected before parsing), wrong `iss`, wrong `aud`, expired, `iat` in the
  future and a rotated key; metadata URLs come from `public_url` whatever the
  `Host`; the `401` carries `resource_metadata`.

#### T2: CIMD and redirect rules
- **What it delivers**: the client document fetcher with its resolver and
  cache, and the redirect URI rules.
- **Design sections**: Contracts → Client ID Metadata Documents, Redirect
  URIs.
- **Acceptance**: tests against a local stub cover a valid document, a
  `client_id` mismatch, a document over 64 KB, a redirect response, a host
  outside the allowlist, a name resolving to `127.0.0.1` or `10.0.0.1`
  (refused, no connection), and caching; loopback on a random port succeeds,
  while non-loopback `http`, other hosts and `https://evil` with a
  loopback-looking path fail with no redirect.

#### T3: `/authorize`, the sign-in code and `control.sock`
- **What it delivers**: `auth code` through `control.sock`, the page, the code
  check with its mutex, the rate limit and authorization codes.
- **Design sections**: Contracts → `/authorize`, State files (single
  writer); Components → control, cli.
- **Acceptance**: tests cover an unknown client or redirect URI (no
  redirect), `plain` or malformed challenges, `unsupported_response_type`, a
  wrong, expired, reused and sixth code, 20 parallel wrong guesses (at most 5
  checked), the per-IP `429`, a `POST` whose parameters differ from the `GET`
  (re-validated), the page headers, the redirect host on the page and the
  loopback warning, and a success redirect with `state` and
  `iss`.

#### T4: `/token`, refresh families, revocation and migration
- **What it delivers**: both grants, refresh families, `auth revoke`, startup
  pruning, `init --force`; static-token code and `rotate-token` removed.
- **Design sections**: Contracts → `/token`, State files; Components → cli.
- **Acceptance**: tests cover a malformed or wrong verifier, a mismatched
  `client_id` or `redirect_uri`, a reused authorization code (family
  revoked), refresh rotation, refresh reuse (family revoked), a revoke racing
  a refresh (the token stays revoked), `auth revoke` emptying `tokens.json`
  and rotating `signing.key`, pruning at startup, `serve` refusing a loose
  mode on either file or the folder, a write into a folder without owner write
  permission naming the folder, the `init` hint when both files are missing and
  the `init --force` hint when either exists, `serve` refusing a leftover
  `credentials` with the `init --force` hint, and `init --force` writing both
  files and deleting `credentials`; an end-to-end test runs the whole flow in
  process.

---

## Decisions

| Question | Decided | Why |
|----------|---------|-----|
| How do clients authenticate? | Built-in OAuth 2.1, replacing the static token in the second iteration | Static headers are not guaranteed on claude.ai; one auth path. → ADR-004 |
| How do clients register? | Client ID Metadata Documents; public clients (`none`) | Supported by default by Claude; pre-registration needs Anthropic's approval; DCR is deprecated. |
| Which CIMD hosts? | `oauth_client_hosts`, default `claude.ai`, `claude.com` | Limits outbound fetches to known clients. |
| How is the CIMD fetch hardened? | https only, no redirects, no proxy, 3 s, 64 KB, resolver drops non-public addresses, cache with TTL (failures: 1 minute), 4 fetches at once | The fetch target is chosen by whoever calls `/authorize`. |
| Allowed redirect URIs? | Listed in the client's document, and either the two claude.ai/claude.com callbacks (exact) or loopback `http` on any port | Claude app and Claude Code callbacks; RFC 8252 for loopback. |
| Where do issuer, resource and audience come from? | `public_url` in `config.toml`, never `Host` | Tunnels choose what `Host` to forward, and loopback speaks plain HTTP. |
| How is sign-in approved? | A one-time code from `herdr-parrot auth code`, single use, 5 minutes, 5 checked attempts | Only someone at the laptop can approve; no auto-approval. |
| Where is OAuth state stored? | `signing.key` and `tokens.json`, both 0600; `credentials` retired | Each file holds one kind of state; with CIMD there are no client credentials. |
| Which folder modes are refused? | Any group or other permission bit; stricter than 0700 is accepted, and a write that needs owner permission says so | Only access by others exposes the secrets. |
| Which hint for missing or malformed state? | `init` when both files are missing, `init --force` when either exists | Plain `init` refuses when either file exists, so its hint would lead nowhere. |
| Who writes the state files? | `serve` alone while it runs (`state.lock` + mutex); the CLI goes through `control.sock` | Atomic rename prevents torn files, not lost updates. |
| Brute force on the sign-in code? | Mutex around check-and-increment; 5 attempts; 5 POSTs per address (IPv6: per /64) per 10 minutes | Parallel guesses cannot exceed the limit; burning the code needs many addresses. |
| Access tokens? | HMAC-SHA256, 1 hour, `iss`/`aud`/`client_id`, MAC checked first with `verify_slice`, no skew | Nothing on disk; constant time; issuer and verifier share a clock. |
| Refresh tokens? | 30 days, SHA-256 stored, rotated in families; reuse before expiry revokes the family; expired ones dropped at startup and on every write; no grace window | Detects stolen tokens; the file does not grow. |
| Reused authorization code? | Refused, and its family revoked | OAuth 2.1 §4.1.3. |
| `POST /authorize`? | Re-validates everything; page framed nowhere, never cached, names client and server | No trust in echoed fields; no clickjacking; the user sees what they approve. |
| Moving from the static token? | `serve` refuses the old format and says to run `init --force`; the static-token code is deleted | A leftover token can never authenticate. |
| How is everyone logged out? | `auth revoke`: delete refresh tokens, rotate the signing key | Takes effect on the next request. |

## Open Questions

None. Claude Code's use of CIMD is confirmed (Problem Analysis).

---

## References

- [MCP authorization (2026-07-28)](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization)
- [MCP client registration: Client ID Metadata Documents](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization/client-registration)
- [Claude connector authentication](https://claude.com/docs/connectors/building/authentication)
- [Claude Code MCP](https://code.claude.com/docs/en/mcp.md)
- [RFC 9728: OAuth Protected Resource Metadata](https://datatracker.ietf.org/doc/html/rfc9728)
- [RFC 8414: Authorization Server Metadata](https://datatracker.ietf.org/doc/html/rfc8414)
- [RFC 8707: Resource Indicators](https://www.rfc-editor.org/rfc/rfc8707.html)
- [RFC 8252: OAuth for native apps (loopback redirects)](https://datatracker.ietf.org/doc/html/rfc8252)
- [RFC 9207: Authorization server issuer identification](https://datatracker.ietf.org/doc/html/rfc9207)
- [OAuth 2.1 draft](https://datatracker.ietf.org/doc/html/draft-ietf-oauth-v2-1-13)

## Related Documents

- [PRD-001](../prds/PRD-001-voice-control-for-herdr-agents.md)
- [DES-001: Foundation](DES-001-foundation.md)
- [ADR-001: static bearer token](../adr/ADR-001-static-bearer-token-auth.md)
- [ADR-004: built-in OAuth](../adr/ADR-004-built-in-oauth-with-one-time-code.md)
- [Tracker](../tracker.md)
