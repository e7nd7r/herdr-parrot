---
title: "ADR-002: Serve MCP over streamable HTTP only, without stdio"
date: 2026-12-14
status: proposed          # proposed while its PR is open; accepted at merge, then never changed
design: DES-001           # the design that made this decision
supersedes: []            # earlier ADRs this one replaces
---

# ADR-002: Serve MCP over streamable HTTP only, without stdio

## Context

Herdr Parrot exists to control Herdr's agents remotely: from the Claude app on
the phone, whose custom connectors reach servers over HTTPS from Anthropic's
infrastructure, and from Claude Code on the laptop. MCP offers two standard
transports: stdio, where the client launches the server as a child process,
and streamable HTTP. The initial scaffold served stdio.

Claude Code can connect to an HTTP MCP server with a static `Authorization`
header, so the laptop does not need stdio to work.

## Options considered

- **Streamable HTTP only** — one way in; every client, laptop included,
  passes the same bearer-token check (ADR-001) over the same code path.
- **Streamable HTTP plus stdio** — zero setup for the laptop, but a second
  entry point that bypasses authentication by design, a second code path to
  keep in step, and a laptop experience that does not exercise what the phone
  depends on.
- **Stdio only, bridged to the network by a separate proxy** — pushes the
  security boundary into a component outside Parrot; rejected because Parrot
  is meant to be the only gate in front of Herdr.

## Decision

Parrot serves MCP only over streamable HTTP, on `127.0.0.1`, behind its
bearer-token check. The binary has no stdio mode. Tests exercise the MCP
handler in process (an in-memory duplex stream), which needs no transport.

## Consequences

- Claude Code on the laptop connects over HTTP with the token, through
  localhost or the public URL; it no longer launches Parrot itself, so
  `herdr-parrot serve` must already be running.
- The authentication path is used every day from the laptop, so a broken
  token setup shows up before it matters on the phone.
- There is no unauthenticated way in.
- Public HTTPS comes from whatever tunnel or reverse proxy is put in front;
  Parrot itself never terminates TLS or listens beyond loopback.
- Revisit, with a superseding ADR, if a client that only speaks stdio becomes
  a target, or if running a long-lived server process proves impractical.
