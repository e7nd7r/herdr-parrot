---
title: "ADR-007: Herdr is the source of truth for names, ids and layout"
date: 2026-12-23
status: proposed          # proposed while its PR is open; accepted at merge, then never changed
design: DES-004           # the design that made this decision
supersedes: []            # earlier ADRs this one replaces
---

# ADR-007: Herdr is the source of truth for names, ids and layout

## Context

Parrot's tools address workspaces, tabs, panes and agents by name, while
Herdr's API takes ids. Something has to map one to the other.

A spike on Herdr 0.7.5 showed that workspace, tab and pane labels set with
Herdr's rename calls appear in its list outputs and sidebar and survive a
session stop and restart. Ids do not last: they change when things close or
are recreated. The owner also works in Herdr by hand, renaming, opening and
closing things while Parrot runs.

## Options considered

- **Parrot keeps its own map of names to ids** — lookups without a snapshot,
  but the map goes stale when ids change and drifts whenever the owner edits
  Herdr by hand, and it must be persisted and repaired.
- **Parrot caches Herdr's state between calls** — fewer Herdr calls, but the
  same drift between refreshes, for a saving of a few milliseconds per call.
- **Herdr is the source of truth** — every call reads Herdr's current state;
  names live in Herdr as labels and agent names.

## Decision

Parrot never stores names, ids or layout of its own. Workspace, tab and pane
labels and agent names live in Herdr, and every tool call resolves them
against Herdr's current state (one `session.snapshot` or equivalent per
call), with no cache between calls. Later features follow the same rule.

It beats a map or a cache because nothing can drift: what the owner sees in
Herdr is exactly what Parrot resolves against.

## Consequences

- Renames made by hand in Herdr work by voice at once, and names survive a
  restart of Parrot or of Herdr's session.
- Every tool call costs at least one snapshot.
- Anything derived from layout is derived on each call too: for example the
  folder of a workspace is read from its first pane, never remembered.
- Herdr's limits become Parrot's: names follow Herdr's formats, and agent
  names are lost when an agent exits (ADR-006).
- Duplicates made by hand cannot be prevented, only reported: a name that
  matches several things is never acted on.
- State about pending actions, such as confirmation codes (ADR-005), is not
  state about Herdr and is allowed.
- Revisit if snapshots become too slow for NFR-02, or if Herdr stops keeping
  labels across restarts.
