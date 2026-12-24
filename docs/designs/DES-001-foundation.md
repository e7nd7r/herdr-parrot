---
title: "DES-001: Foundation — an authenticated remote MCP endpoint in front of Herdr"
date: 2026-12-14
status: approved          # draft -> approved -> implemented (then never edited)
iteration: 1              # bumped on each re-approval before implementation
author: Esteban Dorador
tags: [design, herdr-parrot, foundation, mcp, auth, http]
priority: high
trackId: docs/tracker.md#epic001-f1-tasks
prd: PRD-001
serves: [NFR-01, NFR-02, US-05]  # US-05 AC-3 only
feature: EPIC001-F1
cards: []                 # tracked in docs/tracker.md
adrs: [ADR-001, ADR-002]
related_adrs: []
related_designs: [DES-002, DES-003]  # OAuth and Neovim discovery, split out of this design
supersedes: []
changelog:
  - 2026-12-14 (v1): Initial draft; revised in review round 1 (Neovim discovery split out to DES-003, OAuth to DES-002) and round 2 (host and Origin guard, public_url, log filters, ssh-style permission rule)
  - 2026-12-23 (v1): Note that F8 retires `credentials`
  - 2026-12-23 (v1): Changes found while implementing, agreed with the owner: an error reply with an empty id is `Remote`; side-effect tools report "sent, but no confirmation yet" for any unconfirmed Herdr call, not only at the tool deadline; `O_NOFOLLOW` dropped as redundant with `create_new`; gitleaks named as the CI secret scan
  - 2026-12-23 (v1): Additions made while implementing, approved by the owner: `command` for requests that change something; a port allowed in `public_url`; `allowed_hosts` entries validated at startup; `tool_deadline_secs` and `herdr_max_reply_mb` written to the default `config.toml`; `src/logging.rs` and `src/http/guard.rs`
  - 2026-12-23 (v1): From the PR review: `command` lives on `ToolHerdr`, which only `ToolRunner::run` hands out (`src/mcp/tool.rs`); `serve` refuses limits of zero; a failed folder sync after the rename is a warning
  - 2026-12-23 (v1): Logging revised, approved by the owner: `serve --log-file` writes a log of limited size itself, because launchd would let the file it captures grow without limit; text from requests is cut in log lines; `file-rotate` added
---

# DES-001: Foundation — an authenticated remote MCP endpoint in front of Herdr

## Overview

Herdr's socket controls every agent on the laptop and has no authentication.
This design puts one MCP endpoint in front of it: reachable from the Claude
app and Claude Code, guarded by a bearer token, and speaking to Herdr through
a small async client. It ships one tool, `parrot_status`, which proves the
whole path works. Every later feature (status, readout, prompting,
answering, organizing, alerts) adds tools on top of this base without changing it.

## Goals

1. Only a client holding the token can reach Herdr through Parrot
   (NFR-01 AC-1, US-05 AC-3).
2. Parrot is reachable only through HTTPS provided in front of it, and itself
   listens on loopback only (NFR-01 AC-2).
3. The token never appears in the repository, logs or tool output, and can be
   rotated in under 5 minutes (NFR-01 AC-3, AC-4).
4. A diagnostic call answers in under 1 second at p95 (NFR-02, for the
   diagnostic call only; later features measure their own tools).
5. A walking skeleton demo from Claude Code, the Claude app, and the Claude
   app's voice mode.

## Non-Goals

- Any voice feature: agent status, readout, prompting, naming, answering
  questions, organizing workspaces, push alerts (EPIC001-F2 to F7).
- More than one user, per-client tokens. OAuth is its own feature (DES-002),
  built on top of this one, and replaces the static token there.
- A stdio transport (ADR-002).
- Terminating TLS or managing the tunnel: public HTTPS is provided by
  whatever sits in front of Parrot.
- Herdr protocols older than 17.
- Agents outside Herdr.
- Neovim socket discovery: its own feature and design (DES-003), so this
  crate keeps `unsafe_code = "forbid"` and carries no process-inspection
  dependencies.

---

## Problem Analysis

- Herdr exposes about 90 JSON methods over a Unix socket
  (`~/.config/herdr/herdr.sock`) with no authentication. Anything that reaches
  it can read agents' screens and type into them.
- Herdr answers **one request per connection**, then closes it (measured on
  0.7.5; also documented by `herdr-sdk`). A client must open a new connection
  for every call.
- The development machine runs Herdr 0.7.5, protocol 17; `ping` reports both.
  A socket round trip takes about 0.1 ms, so per-call connections cost nothing
  against NFR-02.
- The Claude app's custom connectors call MCP servers from Anthropic's
  infrastructure over public HTTPS. Claude's docs list a static
  `Authorization` header (`static_headers`) for custom connectors, but users
  report the field missing (see ADR-001), so it is not guaranteed for the
  Claude app. Claude Code can send the header. The second iteration (DES-002)
  replaces the token with OAuth, the dependable path for the Claude app.
- The current scaffold serves stdio with an `echo` placeholder tool.

---

## Architecture Patterns Analysis

### Authentication: OAuth 2.1
> **DEFERRED to DES-002**: the foundation ships the static token so the
> walking skeleton stands on its own; DES-002 adds a built-in OAuth server on
> top and retires the token. → ADR-001, ADR-004

### Authentication: static bearer token (CHOSEN)
One token, generated by Parrot, kept in its configuration folder. → ADR-001

### Transport: stdio, or stdio plus HTTP
> **DISCARDED**: a second, unauthenticated way in and a second code path.
> → ADR-002

### Transport: streamable HTTP only (CHOSEN)
→ ADR-002

### Herdr client: `herdr-sdk` 0.0.1
> **DISCARDED**: synchronous (would run on blocking threads under Tokio), a
> single 0.0.1 release, and no types for the `agent.*` methods later features
> need. Its findings (one request per connection, event subscription) are
> reused.

### Herdr client: our own async client (CHOSEN)
About a hundred lines over Tokio's `UnixStream`, typed only for the methods
Parrot uses. Cheap to replace behind its module boundary, so not an ADR.

### Public exposure
Out of the system: any tunnel or reverse proxy that terminates TLS and
forwards to Parrot's loopback port. Tailscale Funnel is documented as one
example (already installed, free, TLS terminated on the laptop). Cloudflare
named tunnels and ngrok also work; Cloudflare quick tunnels do not (the URL
changes on every start).

---

## Chosen Approach: one authenticated HTTP endpoint, one connection per Herdr call

```
 Claude app (phone) ──HTTPS──▶ Anthropic connector ──HTTPS──┐
                                                            ▼
 Claude Code (laptop, remote URL) ──HTTPS──────────▶  tunnel / reverse proxy
                                                            │  (TLS ends here; external)
                                                            ▼
 Claude Code (laptop, local) ──http://127.0.0.1──▶ herdr-parrot serve  (127.0.0.1:<port>)
                                   ┌──────────────────────────────────────┐
                                   │ http:  host guard → log → auth → /mcp│
                                   │ auth:  Bearer == credentials (const.)│
                                   │ mcp:   rmcp handler, instructions,   │
                                   │        tools (parrot_status)         │
                                   │ herdr: one Unix-socket call per      │
                                   │        call; no ping per call        │
                                   └───────────────────┬──────────────────┘
                                                       ▼
                                         ~/.config/herdr/herdr.sock
```

Trade-offs accepted:
- A leaked token grants full access until rotated (ADR-001).
- `herdr-parrot serve` must be running for either client to work, including
  Claude Code on the laptop (ADR-002).
- Public HTTPS depends on an external tunnel the user sets up once.

---

## Components

### `cli`
Parses the command line with three subcommands: `serve` (run the server),
`init` (create the configuration folder, `credentials` with a new token, and a
default `config.toml`; refuse if `credentials` exists), and `rotate-token`
(replace the token in `credentials`). `init` and `rotate-token` print the
token once, with the line to paste into each client.

### `config`
Owns `~/.config/herdr-parrot/`, laid out like the AWS CLI: `config.toml` for
normal settings and a separate `credentials` file for secrets, so dotfiles can
track the first and ignore the second. Creates the folder with mode 0700,
loads settings with `figment` (defaults, then `config.toml`, then
`HERDR_PARROT_*` environment variables), and reads and writes `credentials`
(0600) atomically, outside figment.

### `herdr`
The async Herdr client. Resolves the socket path, opens one connection per
call, writes one JSON line, reads one JSON line of bounded size, applies a
timeout, and decodes the result or Herdr's error. It does not ping before each call: a
failed connect already means Herdr is not running. Only `parrot_status` pings,
and it reports a protocol older than 17 as unsupported.

### `auth`
Axum middleware in front of `/mcp`. Reads `credentials` on each request with
`tokio::fs` (never a blocking read on the runtime), so a rotation takes effect
at once, and compares the presented bearer token in
constant time. If `credentials` is missing, unreadable, or holds an empty or
whitespace-only token, every request is rejected: an empty value is never
compared. Anything that fails gets `401` and never reaches the MCP handler.

### `http`
Builds the axum app, outermost first: the **host guard**, the request log,
the auth layer, and rmcp's `StreamableHttpService` mounted at `/mcp`. The host
guard wraps the whole router, so it runs before auth and before every route
(`/mcp` now, the OAuth routes of DES-002 later). It allows the host of
`public_url`, every host in `allowed_hosts`, and loopback (`localhost`,
`127.0.0.1`, `[::1]`) always, matching the `Host` header with or without a
port (`127.0.0.1:8787`, `[::1]:8787`); anything else gets `421 Misdirected
Request` and reaches nothing else. The same guard validates `Origin`, as the
MCP streamable HTTP transport requires: no `Origin` header (non-browser
clients) passes; an `Origin` whose host is not in the allowed set, or that is
`null`, gets `403`. rmcp's own `allowed_hosts` check is set to
the same list and kept as defence in depth (it covers `/mcp` only, and runs
after auth). Binds the configured loopback address only, uses JSON responses,
and shuts down cleanly on Ctrl-C.
Runs **stateless**: no `Mcp-Session-Id`, no sessions in memory, so a restart
of `serve` never strands a client. rmcp 3.13's `StreamableHttpServerConfig`
defaults to `legacy_session_mode = true` (sessions for protocol versions
before 2026-07-28; newer versions are always stateless), so Parrot sets
`legacy_session_mode = false` and `json_response = true` explicitly, with no
event store. rmcp then answers `GET` and `DELETE` on `/mcp` with `405` and
`Allow: POST`.

### `mcp`
The `Parrot` MCP handler: server identity, the server instructions, and the
tool router. In this feature, one tool: `parrot_status`. Every tool runs inside
`tokio::time::timeout` with the configured deadline (default 10 s), on top of
the 3 s limit on each Herdr call, so a voice reply never stalls for long. A
tool that legitimately runs longer (for example a future "wait for the agent
to finish") declares its own, longer deadline. A tool
declares its side effects by sending them with `command` (`agent.prompt`,
`pane.send_input`, …): when such
a tool hits its deadline after its write may have reached Herdr, or its Herdr
call ends in `Timeout`, `Io` or `Malformed` after the write started, it reports
"sent, but no confirmation yet" rather than a failure, so the user does not
retry and send the same prompt twice. The per-call limit (3 s) normally fires
before the tool deadline (10 s), so covering the deadline alone would miss the
common case. `NotRunning` and `Remote` stay errors: nothing was sent, or Herdr
said no. Read-only tools keep the generic
timeout sentence.

### `speech`
Turns every error a tool can meet into one short sentence that is safe to
speak and contains no ids, paths, JSON or stack traces.

---

## Contracts

These are what later features build on. Changing one after approval is a
design revision.

### Configuration folder

`~/.config/herdr-parrot/` (mode 0700):

| File | Mode | Written by | Content |
|------|------|------------|---------|
| `credentials` | 0600 | `init`, `rotate-token` | secrets only, TOML; see below |
| `config.toml` | 0644 | `init` (defaults), the user | normal settings, no secrets, safe to keep in a dotfiles repo; see below |

```toml
# Address Parrot listens on. Must be a loopback address.
listen = "127.0.0.1:8787"

# Public base URL of the tunnel, https only, e.g. "https://laptop.example.ts.net".
# Its host is allowed by the host guard; DES-002 builds OAuth URLs from it.
public_url = ""

# Extra hostnames, e.g. a second tunnel: ["parrot.example.com"]. Loopback is
# always allowed; a request whose Host is none of these is rejected before
# anything else runs, which protects against DNS rebinding.
allowed_hosts = []

# Longest a tool may take, in seconds.
tool_deadline_secs = 10

# Largest reply accepted from Herdr, in megabytes.
herdr_max_reply_mb = 8
```

Settings are loaded with `figment`, each layer overriding the one before:

1. defaults compiled into Parrot (`Serialized::defaults(Settings::default())`),
2. `~/.config/herdr-parrot/config.toml` (`Toml::file`; a missing file is fine),
3. environment variables with the `HERDR_PARROT_` prefix (`Env::prefixed`),
   e.g. `HERDR_PARROT_LISTEN=127.0.0.1:9000`,

then extracted into one serde struct:

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub listen: SocketAddr,          // default 127.0.0.1:8787
    pub public_url: Option<String>,  // default none; checked at startup: https, host and optional port, no path
    pub allowed_hosts: Vec<String>,  // default []: loopback is always added
    pub tool_deadline_secs: u64,     // default 10: whole-tool limit, unless a tool sets its own
    pub herdr_max_reply_mb: u32,     // default 8: largest reply line read from Herdr
}
```

Secrets never go through figment. The token is read separately from
`credentials`, so it cannot be set or overridden by an environment variable
and never appears in a dump of `Settings`. Its permissions are checked once,
at startup (below); the per-request read does not check the mode again.

```toml
# ~/.config/herdr-parrot/credentials — never versioned, never logged.
token = "<64 lowercase hex characters: 32 random bytes from the OS>"
```

F8 (DES-002) retires `credentials`: OAuth state moves to `signing.key` and
`tokens.json`, and `init --force` deletes this file.

Every write to `credentials` is atomic:

1. open a temporary file with a random name in the same folder, with
   `create_new(true)` and `mode(0o600)` (`OpenOptionsExt`), so it never exists
   with looser permissions and never follows a planted link (exclusive creation
   fails on an existing symlink, even a dangling one, so `O_NOFOLLOW` would add
   nothing but a `libc` dependency);
2. write, then `fsync` the file;
3. `rename` it over `credentials`;
4. `fsync` the folder, so the rename survives a crash; a failure here is only a
   warning, because the old token is already gone and the new one must still be
   printed;
5. on any error before the rename completes, remove the temporary file.
 A reader therefore sees the old token or the new one,
never a partial file, and the file never exists with looser permissions.

`serve` refuses to start, with a one-line message, when `credentials` is
missing or holds an empty token, `credentials` is readable or writable by
group or others, the folder is not 0700, `listen` is not a loopback
address, `public_url` is not https with only a host and an optional port, an
`allowed_hosts` entry has a scheme, port or path (it could never match), or
`tool_deadline_secs` or `herdr_max_reply_mb` is 0 (every tool call would fail
while the server looked healthy). This is ssh's rule for private keys: loose permissions are an error,
not a warning. While
running, an empty or unreadable `credentials` rejects every request.

`serve` starts but logs a warning when:
- `public_url` is unset and `allowed_hosts` is empty: every request through a
  tunnel will be rejected by the host guard, which otherwise looks like a
  broken tunnel.

### Herdr client

```rust
pub struct HerdrClient { /* socket path, timeout, reply cap, AtomicU64 request id */ }

impl HerdrClient {
    /// Socket path from HERDR_SOCKET_PATH, else ~/.config/herdr/herdr.sock.
    pub fn from_env() -> Self;

    /// One request on a fresh connection. No ping, no version check.
    pub async fn call<P: Serialize, R: DeserializeOwned>(
        &self, method: &str, params: P,
    ) -> Result<R, HerdrError>;

    pub async fn ping(&self) -> Result<HerdrInfo, HerdrError>;
}

pub struct HerdrInfo { pub version: String, pub protocol: u32 }

#[derive(Debug, thiserror::Error)]
pub enum HerdrError {
    NotRunning,                         // connect failed with NotFound or ConnectionRefused
    Io(#[source] std::io::Error),       // any other I/O failure: EACCES, reset mid-read, write error
    Timeout,                            // no reply within 3 s
    Malformed(String),                  // not the expected JSON, wrong id, over the cap, EOF, empty
    Remote { code: String, message: String }, // Herdr answered with an error
    UnsupportedProtocol { found: u32 }, // only from parrot_status: protocol older than 17
}
```

Reading the reply: at most `herdr_max_reply_mb` megabytes are read
(`take(limit)` on the stream) up to the first newline. A reply that hits the
limit, ends at EOF without a newline, or is empty is `Malformed`; it never
waits for the timeout and never grows memory past the limit. Tools that read
pane text ask Herdr for the last N lines only, never the whole scrollback.

Wire format (unchanged from Herdr): request
`{"id":"<n>","method":"…","params":{…}}\n`, reply one line with either
`result` or `error: {code, message}`, then Herdr closes the connection.
`<n>` comes from an `AtomicU64` counter in `HerdrClient`; the reply's `id`
must match or the reply is `Malformed`, with one exception: an `error` reply
whose `id` is `""` is `Remote`, because Herdr answers that way when it cannot
parse a request (unknown method, missing parameter). Every call uses its own connection,
so a late reply can never be read as another request's answer.

Tools do not hold a `HerdrClient`. A handler keeps a `ToolRunner`, whose `run`
applies the deadline, logs the outcome and gives the tool's body a `ToolHerdr`:

```rust
impl ToolRunner {
    pub fn new(herdr: HerdrClient, deadline: Duration) -> Self;
    pub async fn run<F>(&self, name: &'static str, body: impl FnOnce(ToolHerdr) -> F)
        -> CallToolResult
    where F: Future<Output = Result<String, HerdrError>>;
}

/// Created only by `ToolRunner::run`, once per run.
impl ToolHerdr {
    pub async fn ping(&self) -> Result<HerdrInfo, HerdrError>;
    /// A read-only request.
    pub async fn call<P, R>(&self, method: &str, params: P) -> Result<R, HerdrError>;
    /// A request that changes something. Remembers that the write started.
    pub async fn command<P, R>(&self, method: &str, params: P) -> Result<R, HerdrError>;
}
```

`command` is separate from `call` because a tool with side effects may look
something up first: if only that lookup hangs, nothing was sent and "I sent it"
would be false. It exists only on `ToolHerdr` so that no command can go out
untracked, be reported as failed, and be sent twice. A changing request sent
with `call` by mistake is not caught by the types; reviews must watch for it.

### Spoken errors

```rust
pub trait Spoken { fn spoken(&self) -> String; }
```

| Error | Sentence |
|-------|----------|
| `NotRunning` | "Herdr isn't running on the laptop." |
| `Timeout` | "Herdr didn't answer in time." |
| `UnsupportedProtocol { found }` | "This Herdr is too old; Parrot needs protocol 17 or newer and found {found}." |
| `Io(_)` | "Parrot couldn't talk to Herdr." (details go to the log only) |
| tool deadline reached, read-only tool | "That took too long, so I stopped waiting." |
| side-effect tool, write may have gone out, then tool deadline, `Timeout`, `Io` or `Malformed` | "I sent it, but I don't have a confirmation yet." (not marked `isError`) |
| `Remote { .. }` | "Herdr refused that request." (details go to the log only) |
| `Malformed(_)` | "Herdr sent an answer Parrot couldn't read." (details go to the log only) |

`impl From<HerdrError> for CallToolResult` turns each error into its sentence
with `isError: true`, so a tool's handler can use `?`. These are tool results,
never JSON-RPC errors: protocol-level errors are kept for malformed requests
such as invalid parameters.

### Tool results

Every tool returns plain text written to be spoken: short sentences, no raw
JSON, no ids. This is the base NFR-03 later measures.

`parrot_status` takes no arguments and returns, for example:

> Herdr 0.7.5 is reachable on protocol 17, with 8 agents.

It calls `ping`, then `agent.list`. If `ping` reports a protocol older than 17
it stops there and returns `UnsupportedProtocol` as its spoken error. This is
the only place the protocol is checked; other tools trust the connection.

### Server instructions

Sent to every client in the `initialize` response. This feature ships:

> Herdr Parrot controls coding agents running in the user's Herdr terminal
> workspaces. The user is often speaking, away from the screen: keep replies
> short and plain, and never read out ids, paths or code.
> Agents are called by names agreed with the user. When an agent has no
> agreed name, propose one and ask; use it only after the user agrees or gives
> another. Never rename an agent without asking.

Later features append their own rules.

### HTTP

| Request | Response |
|---------|----------|
| `POST /mcp` with `Authorization: Bearer <token>` | handled by rmcp, JSON response |
| `/mcp` with no, malformed or wrong token | `401`, `WWW-Authenticate: Bearer`, body `unauthorized`; Herdr is not called |
| any path, `Host` not loopback, not `public_url`'s host and not in `allowed_hosts` | `421`, before auth and before any route (DNS-rebinding protection) |
| any path, `Origin` present and not an allowed host (or `null`) | `403`, in the same guard; no `Origin` passes |
| `GET /mcp` or `DELETE /mcp`, authenticated | `405 Method Not Allowed`, `Allow: POST` (no sessions, no server-sent stream) |
| any other path | `404` |

### Logging

To stderr, or with `serve --log-file <path>` to that file; level from
`RUST_LOG` (default `info`). One line per request:
method, path, status, duration in ms; one line per tool call: tool name,
outcome, duration in ms. Never logged: the `Authorization` header, the token,
request or response bodies, tool output, pane text.

**Limited size.** The LaunchAgent uses `--log-file`. launchd can only append a
job's output to one file, which strangers could grow through the public address
until the disk is full. Parrot sets its file aside at 10 MB (`.1` to `.4`) and
deletes the oldest, so 5 files take about 50 MB at most. The limit is on size, not
time: a flood can fill the disk within a day. Panics and the error that ends
`serve` go to the file too, because nobody sees the LaunchAgent's stderr.

**Limited lines.** The method, path and `Host` of a request are cut at 200
characters, counted after escaping, in the request log and in the host guard. A
log of limited size can still be flushed by junk; short lines make that slower.

Dependencies log message bodies at debug and trace, and appending directives
to `RUST_LOG` is not enough: `EnvFilter` applies the most specific matching
directive, so `RUST_LOG=rmcp::transport=trace` would beat `rmcp=warn`. Parrot
therefore puts **two filters** on the log layer, and an event must pass both
(`layer.with_filter(env_filter.and(cap))`):

1. the `RUST_LOG` `EnvFilter` (default `info`);
2. a fixed `tracing_subscriber::filter::Targets` built in code, which caps
   `rmcp`, `hyper`, `hyper_util`, `h2`, `axum`, `tower`, `tower_http` at
   `WARN` and leaves other targets at `TRACE`.

No `RUST_LOG` value can raise those crates past `WARN`. Parrot's own code never
logs bodies, headers or tokens at any level.

---

## Dependencies

Verified on crates.io on 2026-12-14. Implementers install exactly these;
anything else is an escalation.

| Crate | Version | For |
|-------|---------|-----|
| `rmcp` | 3.13.0, features `server`, `macros`, `transport-streamable-http-server` (drop `transport-io`) | MCP protocol and HTTP service |
| `axum` | 0.8.9 | HTTP app and middleware |
| `tokio` | 1.54.2, features `macros`, `rt-multi-thread`, `net`, `io-util`, `time`, `signal`, `fs` | runtime, Unix socket, timeouts, Ctrl-C |
| `clap` | 4.6.10, feature `derive` | command line |
| `thiserror` | 2.0.21 | typed errors |
| `getrandom` | 0.4.4 | token generation |
| `file-rotate` | 0.9.0 (exact; verified on crates.io on 2026-12-23) | log files of limited size |
| `subtle` | 2.6.1 | constant-time token comparison |
| `figment` | 0.10.19, features `toml`, `env` | layered settings: defaults, `config.toml`, `HERDR_PARROT_*` |
| `toml` | 1.2.3 | reading and writing `credentials`; writing the default `config.toml` |
| `serde`, `serde_json` | 1.0.230, 1.0.157 | wire format (serde_json moves to dependencies) |
| `schemars`, `anyhow`, `tracing`, `tracing-subscriber` | as already pinned | unchanged |

---

## Usage Examples

```sh
herdr-parrot init                 # prints the token once
herdr-parrot serve                # listens on 127.0.0.1:8787
tailscale funnel --bg 8787        # one example of a tunnel
```

Claude Code (`~/.claude.json` or `.mcp.json`):

```json
{
  "mcpServers": {
    "herdr-parrot": {
      "type": "http",
      "url": "https://laptop.example.ts.net/mcp",
      "headers": { "Authorization": "Bearer <token>" }
    }
  }
}
```

Claude app: Settings → Connectors → Add custom connector → URL
`https://laptop.example.ts.net/mcp`, request header `authorization` =
`Bearer <token>`, where the header field is offered (see ADR-001). Where it
is not, the Claude app waits for DES-002's OAuth sign-in.

---

## File Structure

```
src/
  main.rs            # cli dispatch only
  lib.rs
  cli.rs
  config.rs
  logging.rs         # RUST_LOG filter, the fixed cap and the log file
  speech.rs
  herdr/
    mod.rs           # HerdrClient, HerdrInfo
    error.rs         # HerdrError
  http/
    mod.rs           # app builder, serve
    auth.rs          # bearer middleware
    guard.rs         # Host and Origin check
  mcp/
    mod.rs           # Parrot handler, identity, instructions
    status.rs        # parrot_status
    tool.rs          # ToolRunner, ToolHerdr: deadline, outcome, wording
tests/
  support/           # scripted fake Herdr, throwaway home folder, bare HTTP client
  config.rs
  end_to_end.rs      # the real binary: init, serve, tool call, rotation, Ctrl-C
  herdr_client.rs
  http_auth.rs
  mcp_handler.rs
docs/
  deploy.md          # setup, tunnel examples, client configuration
```

---

## Feature

- **Card**: EPIC001-F1 (tracked in `docs/tracker.md`)
- **What it delivers**: a running, authenticated MCP endpoint that reaches
  Herdr, with one diagnostic tool, usable from Claude Code and the Claude app.
- **Serves**: PRD-001/NFR-01 (AC-1 to AC-4), PRD-001/NFR-02 (diagnostic call),
  PRD-001/US-05 (AC-3)
- **Depends on**: nothing.
- **Acceptance**:
  - [ ] A request to `/mcp` with no token, a malformed header or a wrong token
    gets `401`, and Herdr receives no call.
  - [ ] `serve` listens on loopback only, and the endpoint is reachable from
    outside the laptop only through the HTTPS tunnel.
  - [ ] The token appears in no log line, tool result or tracked file; a
    secret scan runs in CI.
  - [ ] Rotating the token and reconnecting both clients takes under 5
    minutes, and the old token is refused immediately after rotation.
  - [ ] `parrot_status` answers in under 1 s at p95 through the tunnel.
  - [ ] Walking skeleton: `parrot_status` works from Claude Code, from the
    Claude app, and from the Claude app's voice mode.

### Tasks

#### T1: Herdr client
- **What it delivers**: `HerdrClient` with `call`, `ping` and `HerdrError`.
- **Design sections**: Contracts → Herdr client.
- **Acceptance**: tests against a scripted fake socket cover a successful
  call, Herdr not running (`NotFound`, `ConnectionRefused`), a permission
  error on the socket (`Io`), a timeout, an error reply (`Remote`), a malformed
  reply, a
  reply over the size cap, and EOF before a newline; a
  fresh connection is opened per call and `call` never pings.

#### T2: Configuration and token
- **What it delivers**: the configuration folder (`config.toml` and
  `credentials`), `init`, `rotate-token`, and `serve`'s startup checks.
- **Design sections**: Components → cli, config; Contracts → Configuration
  folder.
- **Acceptance**: `init` creates the folder 0700 and `credentials` 0600 and
  refuses a second run; `rotate-token` changes the token through an atomic
  write; `serve` refuses a missing or empty token, a group- or world-readable
  `credentials`, a folder not at 0700 and a non-loopback `listen`, and warns
  when neither `public_url` nor `allowed_hosts` is set.

#### T3: HTTP and authentication
- **What it delivers**: the axum app, bearer middleware, host check, request
  log, graceful shutdown; stdio and `echo` removed.
- **Design sections**: Components → auth, http; Contracts → HTTP, Logging.
- **Acceptance**: tests show no, malformed and wrong tokens get `401` without
  reaching the handler; the right token reaches it; a token rotated on disk is
  enforced on the next request; an emptied or unreadable `credentials` rejects
  every request, including one with an empty bearer; authenticated `GET` and
  `DELETE` on `/mcp` get `405` and no response carries `Mcp-Session-Id`; an
  unknown `Host` gets `421` on every path without reaching auth, while
  `127.0.0.1:8787`, `[::1]:8787` and `public_url`'s host pass; a foreign or
  `null` `Origin` gets `403`, no `Origin` passes; with
  `RUST_LOG=trace` and with per-module directives such as
  `rmcp::transport=trace,hyper::proto=trace`, captured logs from a full request
  contain neither the token nor any pane text.

#### T4: MCP handler and status tool
- **What it delivers**: the `Parrot` handler with server identity and
  instructions, `parrot_status`, and the spoken-error mapping.
- **Design sections**: Components → mcp, speech; Contracts → Spoken errors,
  Tool results, Server instructions.
- **Acceptance**: in-process tests show the instructions in `initialize`,
  `parrot_status`'s sentence against the fake Herdr, protocols 17 and 19
  accepted and 16 answered with `UnsupportedProtocol`, a tool past its
  deadline answered with the deadline sentence (and a side-effect test tool
  past its deadline after writing answered with the "sent, but no
  confirmation yet" sentence), and each `HerdrError`
  returned as its sentence with `is_error`. Every in-process test shuts the
  server down gracefully (cancel the client, then await the server task with
  a timeout and assert it ended `Ok`), never with `abort()`.

#### T5: Deployment guide and walking-skeleton demo
- **What it delivers**: `docs/deploy.md` (init, serve, a tunnel example,
  client setup, rotation) and a secret scan in CI: the gitleaks 8.30.1 Linux
  binary, checked against a SHA-256 pinned in the workflow, over the full git
  history (`fetch-depth: 0`).
- **Design sections**: Usage Examples; Feature → Acceptance.
- **Acceptance**: following the guide, `parrot_status` works from Claude Code,
  the Claude app and voice mode; p95 latency through the tunnel is recorded
  under 1 s; a rotation is timed under 5 minutes.

---

## Decisions

| Question | Decided | Why |
|----------|---------|-----|
| How do clients authenticate? | Static bearer token, for this first iteration only | Claude Code sends a fixed header; OAuth (DES-002) replaces the token in the second iteration. → ADR-001, superseded by ADR-004 |
| Where does the token live? | `~/.config/herdr-parrot/credentials`, 0600, separate from `config.toml` | AWS CLI layout: config can be versioned, secrets cannot. An environment variable would need a file anyway. |
| How is it rotated? | `rotate-token`, written atomically; the server re-reads `credentials` per request | The old token stops working at once, no restart, and no request sees a partial file. |
| What if `credentials` is empty or unreadable at runtime? | Reject every request | Comparing against an empty value could admit an empty bearer. |
| Which transport? | Streamable HTTP only | One authenticated way in. → ADR-002 |
| Which HTTP stack? | axum 0.8.9 with rmcp's `StreamableHttpService` | rmcp's service is a tower service; auth fits as a layer in front. |
| Which Herdr client? | Our own async client | `herdr-sdk` is 0.0.1, synchronous, and lacks `agent.*` types; ours is small and replaceable. |
| Which Herdr versions? | Protocol 17 or newer | 17 is the installed version; older ones lack methods Parrot uses. |
| Request ids? | `AtomicU64` counter; one connection per call | No `uuid` dependency; with one request per connection a late reply cannot reach another request. |
| How big may a Herdr reply be? | Capped at `herdr_max_reply_mb` (default 8 MB); overflow, EOF or truncation is `Malformed` | A misbehaving peer cannot grow memory without bound; pane tools request the last N lines. |
| When is the protocol checked? | Only in `parrot_status`, by its own `ping`; no ping per call | A failed connect already maps to `NotRunning`; a ping per call doubled socket traffic and worst-case latency. |
| How is it exposed publicly? | Any external HTTPS tunnel; Funnel as the example | Exposure is deployment, not part of the system. |
| Streaming or JSON responses? | JSON (`json_response`) | Tools are request–response; avoids tunnels' uneven streaming support. |
| Stateful or stateless? | Stateless: `legacy_session_mode = false`, set explicitly | No feature needs server-initiated messages, and stateless survives restarts. Revisit for push notifications. |
| How long may a tool run? | `tokio::time::timeout` per tool, 10 s default, configurable; long-running tools set their own; 3 s per Herdr call stays | Several Herdr calls in one tool could otherwise add up to a long silence. |
| A side-effect tool gets no confirmation (tool deadline, or `Timeout`, `Io`, `Malformed` after the write started)? | Report "sent, but no confirmation yet", not a failure | The write may already be in Herdr; a failure would invite a duplicate retry. The 3 s call limit fires before the 10 s deadline, so both need the rule. |
| How does a tool mark a side effect? | It sends it with `ToolHerdr::command`; everything else uses `call` | Marking the whole tool would claim "I sent it" when only a lookup before the command had hung. Only `ToolRunner::run` hands out a `ToolHerdr`, so tracking cannot be bypassed. |
| May `public_url` have a port? | Yes; still no path, query, fragment or user | Tailscale Funnel also serves on 8443 and 10000. The host guard ignores ports. |
| Are `allowed_hosts` entries validated? | Yes: plain hostnames only, else `serve` refuses to start | An entry with a scheme, port or path could never match, which looks like a broken tunnel. |
| Which settings does the default `config.toml` list? | All of them, `tool_deadline_secs` and `herdr_max_reply_mb` included; 0 is refused for both | The user can see and change every limit without reading the code; 0 would fail every tool call. |
| Where do the log filters and the host guard live? | `src/logging.rs` and `src/http/guard.rs` | Each is a security control of its own. Apart from the auth layer, they stay unchanged when OAuth replaces it. |
| An error reply with an empty `id`? | `Remote`; every other id mismatch is `Malformed` | Herdr 0.7.5 sends `""` when it cannot parse a request; with one connection per call the reply can only be ours. |
| What scans for secrets in CI? | gitleaks 8.30.1 binary with a pinned SHA-256, full history | No third-party action, and no permission beyond `contents: read`. |
| What does `serve` warn about at startup? | No `public_url` and empty `allowed_hosts` | Otherwise every tunneled request fails the host guard, which looks like a broken tunnel. |
| Loose permissions on `credentials`? | Refuse to start (like ssh); no per-request mode check | One rule; a secret readable by others is an error, and the check is not repeated on the hot path. |
| How is `credentials` read per request? | `tokio::fs` | No blocking file I/O on the async runtime. |
| Where is the host checked? | One outermost guard over the whole router, before auth; rmcp's check kept as defence in depth | rmcp's check covers `/mcp` only and runs after auth, so unknown hosts got `401` and non-MCP routes had no check. |
| Is `Origin` validated? | Yes, in the host guard: absent passes, foreign or `null` gets `403` | Required by the MCP streamable HTTP transport against DNS rebinding. |
| One public host or several? | An `allowed_hosts` list; loopback always allowed | Tailscale and Cloudflare (or any two tunnels) can serve Parrot at the same time. |
| Where are listen address and allowed hosts set? | `config.toml` | Keeps the launch command plain; holds no secrets, so it can be versioned. |
| How are settings loaded? | `figment`: defaults, `config.toml`, `HERDR_PARROT_*` env vars, last wins | One typed struct, overridable per run without editing the file. |
| Do secrets go through figment? | No: `credentials` is read on its own | A secret can then never leak through an env var or a settings dump. |
| Who writes the LaunchAgent's log? | `serve`, with `--log-file`: 5 files of 10 MB | launchd never rotates what it captures, and rotating only at a restart leaves the size unlimited in between. |
| Can `RUST_LOG` expose bodies? | No: the `RUST_LOG` filter AND a fixed `Targets` cap (HTTP and MCP crates at `warn`) | Appended directives lose to more specific ones; a second filter cannot be overridden. |
| Where does CI run? | GitHub-hosted `ubuntu-latest` only, for now; macOS CI is deferred because GitHub's hosted macOS runners are not picking up jobs (capacity) | Fork PRs on a public repo must not run on a personal machine. Restoring macOS CI is a follow-up task under EPIC001-F9, the first feature with macOS-only code. |
| How do errors reach the user? | One spoken sentence per error type | Replies are spoken; details stay in the log. |
| Which Herdr errors exist? | One `HerdrError` (thiserror): `NotRunning`, `Io`, `Timeout`, `Malformed`, `Remote`, plus `UnsupportedProtocol` from `parrot_status` | `Io` keeps permission and reset errors from being misreported as "not running". |
| Tool error or protocol error? | Tool result with `isError: true` via `From`; JSON-RPC errors only for invalid requests | The assistant can read and speak a tool error; a protocol error looks like a broken server. |

---

## References

- [Claude connector authentication](https://claude.com/docs/connectors/building/authentication)
- [Claude Code MCP](https://code.claude.com/docs/en/mcp.md)
- [MCP authorization specification](https://modelcontextprotocol.io/specification/latest/basic/authorization)
- [Tailscale Funnel](https://tailscale.com/kb/1223/funnel)
- [herdr-sdk 0.0.1](https://docs.rs/herdr-sdk)

## Related Documents

- [PRD-001](../prds/PRD-001-voice-control-for-herdr-agents.md)
- [ADR-001: static bearer token](../adr/ADR-001-static-bearer-token-auth.md)
- [ADR-002: streamable HTTP only](../adr/ADR-002-streamable-http-only.md)
- [DES-002: OAuth](DES-002-oauth.md)
- [DES-003: Neovim socket discovery](DES-003-nvim-socket-discovery.md)
- [Technical notes](../research/technical-notes.md)
- [Tracker](../tracker.md)
