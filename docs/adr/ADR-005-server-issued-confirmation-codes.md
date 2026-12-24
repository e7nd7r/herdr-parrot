---
title: "ADR-005: Confirm dangerous actions with server-issued, single-use, short-lived codes"
date: 2026-12-23
status: proposed          # proposed while its PR is open; accepted at merge, then never changed
design: DES-004           # the design that made this decision
supersedes: []            # earlier ADRs this one replaces
---

# ADR-005: Confirm dangerous actions with server-issued, single-use, short-lived codes

## Context

US-04 AC-4: when the user asks to close something, they hear exactly what
will close, including any agent still working, and it closes only after they
say yes; a no, or no answer, closes nothing. Closing a pane kills the agent
in it, and nothing brings it back.

The assistant is a voice model calling Parrot's tools. Server instructions
can tell it to ask first, but a single tool call carries no evidence that it
did. Parrot is stateless JSON over streamable HTTP (ADR-002): it answers each
request and cannot send the client a request in the middle of a tool call.
Parrot cannot hear the user either way.

Later features will have other dangerous actions that need the same guard.

## Options considered

- **A `confirm: true` flag on `close`** — simple, but the assistant can send
  it on the first call, so nothing forces a question.
- **MCP elicitation** — rmcp 3.13 supports it, but it needs a
  server-to-client request mid-call, which a stateless server cannot make, and
  it shows a form where voice needs a spoken yes.
- **Server instructions only** — no mechanism at all; one careless call
  closes a working agent.
- **Server-issued codes** — the first call acts on nothing and returns a
  description plus a code; only a second call carrying that code acts.

## Decision

Dangerous actions take two calls. The first does nothing and returns exactly
what would happen, plus a code. Codes are random, single use, expire after
about two minutes, and are bound to one action, one target and a fingerprint
of what was described. For a close, the fingerprint is a set of typed entries: which panes and
agents would close and their names, in every workspace that closes, plus the
effects the description mentioned (a tab that closes with its last pane, a
workspace that closes with its last pane, every workspace sharing a main
checkout's repository that Herdr closes with it, linked or not); agent status is left out, because the description already says
what is working and a status flip changes nothing about the decision. Pending codes live in memory in the running server.
On the second call Parrot spends the code, takes one fresh snapshot, finds
the pending target by its id in it, and acts only if the fingerprint still
matches (nothing appeared, disappeared or was renamed, and the tab and
workspace effects are the same) and the call names that same target; otherwise it refuses and
the flow starts over.
Pending codes are the only state Parrot keeps, and they are about pending
actions, not about Herdr (ADR-007). The mechanism is generic: it knows actions, targets and
fingerprints, not Herdr or closing. Every close, of any kind, uses it.

It beats a flag because the code cannot exist before the description was
returned, so the assistant has always received the description before it
can act. It beats elicitation because it needs nothing from the transport.

## Consequences

- The assistant always has the preview in hand before acting, and the server
  instructions tell it to read it aloud, wait for a clear yes and never read
  the code aloud; the result text itself carries only the code.
- It does not prove the user said yes: an assistant that ignores its
  instructions can send the code straight back. Approval by push notification
  for critical actions is a possible later step.
- The description must follow Herdr's own rules for what a close takes with
  it (last panes, worktree groups); an action Herdr refuses outright, such as
  closing a workspace's only tab, gets no code at all.
- Each dangerous action costs two round trips through the assistant.
- A restart of `serve` drops pending codes; the user just asks again.
- A small window remains between the re-check and the action.
- Later dangerous actions reuse the same mechanism instead of inventing their
  own.
- Revisit if Parrot becomes stateful with a transport that supports a spoken
  confirmation, or if push approval is built.
