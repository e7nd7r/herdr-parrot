---
title: "ADR-006: Store agreed agent names as Herdr agent names, apart from pane labels"
date: 2026-12-23
status: proposed          # proposed while its PR is open; accepted at merge, then never changed
design: DES-004           # the design that made this decision
supersedes: []            # earlier ADRs this one replaces
---

# ADR-006: Store agreed agent names as Herdr agent names, apart from pane labels

## Context

US-03 AC-4 and AC-5: agents are called by names agreed with the user, and the
name then shows on that agent in Herdr. Later features (prompting, readouts,
status) address agents by these names.

Herdr has two kinds of name. The agent name (`agent.rename`) must match
`[a-z][a-z0-9_-]{0,31}`, is unique among live agents, and is accepted as the
target of every `agent.*` call, but Herdr clears it when the agent exits, is
released or is replaced. The pane label (`pane.rename`) is free text, has no
uniqueness, and survives the agent restarting. US-04 lets the user name panes
by voice, so pane labels already have an owner.

## Options considered

- **Herdr agent name** — unique and validated, usable directly by every
  `agent.*` call; lost when the agent restarts.
- **Pane label** — survives restarts, but free text with duplicates, not a
  target for `agent.*` calls, and it would overwrite the user's own pane
  names.
- **Both** — two copies that drift (one is cleared on restart, the other is
  not), and renaming an agent would still overwrite the pane's name.

## Decision

Agreed names are Herdr agent names, set with `agent.rename`. Pane labels stay
the panes' own names, set only by renaming a pane. Parrot validates names
against Herdr's rule and refuses invalid or taken ones; it never rewrites
them. When the user says a name with spaces or capitals, the assistant
proposes the normalized form (`front-end` for "Front End") and uses it after
the user agrees. Like every name, agent names are read from Herdr on each
call and never stored in Parrot (ADR-007).

It beats the pane label because uniqueness and `agent.*` targeting come from
Herdr itself, and it beats keeping both because there is one source of truth.

## Consequences

- Later features target agents by name with no lookup table in Parrot.
- After an agent restarts its name is gone; `list` shows it as having no
  agreed name and the assistant proposes again, perhaps the pane's label.
- Names are limited to Herdr's character set, and the same format applies to
  workspace, tab and pane labels so one rule covers every name.
- Naming is guarded by the server instructions only, not by a confirmation
  code: it is reversible.
- Revisit if Herdr keeps agent names across restarts, or if losing names on
  restart proves annoying enough to justify storing them in Parrot.
