---
title: "DES-004: Workspaces by voice — list, create, rename, switch to and close, start and name agents"
date: 2026-12-23
status: draft             # draft -> approved -> implemented (then never edited)
iteration: 2              # bumped on each re-approval before implementation
author: Esteban Dorador
tags: [design, herdr-parrot, mcp, workspaces, confirmation, agents]
priority: high
trackId: docs/tracker.md#epic001-f6-tasks
prd: PRD-001
serves: [US-04, US-03]    # US-04 all criteria; US-03 AC-4 and AC-5 only
feature: EPIC001-F6
cards: []                 # tracked in docs/tracker.md
adrs: [ADR-005, ADR-006, ADR-007]
related_adrs: [ADR-002]
related_designs: [DES-001]
supersedes: []
changelog:
  - 2026-12-23 (v1): Initial draft
  - 2026-12-23 (v2): Owner review round 1. Workspace required on every tool that acts inside one; targets resolve by label, then Herdr id, then (panes) agent name, with no picking on collisions and the full list on a miss; one name format for everything, validated by Parrot and normalized by the assistant; uniqueness scopes; `list` returns everything with optional filters; close fingerprint without status; last-pane and replacement-tab previews; argument character rule dropped after the shell-injection spike; deny list refuses prefixes; `agent.start` waits up to 5 s; `create` tab takes a first-pane label; Herdr is the source of truth (ADR-007); spikes recorded in the technical notes
---

# DES-004: Workspaces by voice — list, create, rename, switch to and close, start and name agents

## Overview

DES-001 gave Parrot an authenticated MCP endpoint with one diagnostic tool.
This design adds seven tools that let the user organize Herdr by voice:
`list`, `create`, `rename`, `switch_to`, `close`, `start_agent` and
`name_agent`. Things are called by their names in Herdr: workspace, tab and
pane labels and agent names. Herdr ids are accepted as a fallback and
returned when a name is ambiguous or unknown, but never read aloud. Parrot
stores no names, ids or layout: every call reads Herdr's current state
(ADR-007). Closing anything takes two calls: the first describes exactly what
would close and hands out a short-lived code, and only a second call carrying
that code closes (ADR-005). Agreed agent names are Herdr agent names
(ADR-006).

## Goals

1. Create a workspace, tab or pane with a given name; a workspace in a folder
   the user names, a pane placed by direction and ratio (US-04 AC-1).
2. Rename a workspace, tab or pane, after which the new name resolves
   (US-04 AC-2).
3. Bring a workspace, tab, pane or agent to the front (US-04 AC-3).
4. Close nothing until the user has heard exactly what will close, including
   working agents, and the assistant comes back with a server-issued code
   (US-04 AC-4). → ADR-005
5. Show agents with no agreed name so the assistant proposes one, and store
   agreed names in Herdr (US-03 AC-4, AC-5). → ADR-006
6. Start a configured agent kind in a new pane, refusing arguments that turn
   off the agent's own permission checks.
7. Never act on a guess: an ambiguous or unknown target does nothing and
   returns what exists.

## Non-Goals

- **Arranging panes** (EPIC001-F10, US-10, designed later as DES-005):
  resizing (`layout.set_split_ratio`, `pane.resize`), swapping (`pane.swap`),
  repositioning inside a tab (no direct Herdr call; needs a spike on
  `layout.export` and `layout.apply`), moving a pane to another tab (refused
  while an agent runs in it, because `pane.move` is reported to kill the agent
  in the moved pane), and zoom (`pane.zoom`). A pane's initial ratio at
  creation is in scope.
- Reordering workspaces and tabs, and saved layouts (still deferred in
  PRD-001).
- A per-tool size cap on results (NFR-03 stays open) and pagination.
- Proving that the user said yes. The confirmation flow forces the assistant
  to ask; it cannot hear the answer.
- Prompting agents and reading their replies (EPIC001-F4, EPIC001-F3).
- Guessing or searching for project folders, and fuzzy matching of names.
- Addressing things by position ("tab 2"): positions change as soon as
  something closes.

---

## Problem Analysis

Facts, checked against Herdr 0.7.5 on protocol 17. The spikes are recorded in
[the technical notes](../research/technical-notes.md#spikes-for-workspaces-by-voice-herdr-075-2026-12-23).

- `session.snapshot` returns the whole tree in one call: workspaces (label,
  number, tab count, pane count, aggregate agent status, active tab), tabs
  (label, number, pane count), panes (label, agent, agent status, cwd),
  agents (name, agent kind, agent status, pane), and the focused ids. Agent
  status is one of `idle`, `working`, `blocked`, `done`, `unknown`.
- Creating: `workspace.create {cwd?, label?, focus?}`,
  `tab.create {workspace_id?, cwd?, label?, focus?}` (which also creates the
  tab's first pane),
  `pane.split {target_pane_id?, workspace_id?, direction: right|down, ratio?, cwd?, focus?}`.
- Renaming: `workspace.rename {workspace_id, label}`,
  `tab.rename {tab_id, label}`, `pane.rename {pane_id, label}`,
  `agent.rename {target, name}`.
- Focusing: `workspace.focus`, `tab.focus`, `pane.focus`, `agent.focus {target}`.
- Closing: `workspace.close`, `tab.close`, `pane.close`. Closing the last
  pane of a tab closes the tab; if it was the workspace's last tab, Herdr
  creates a new tab with one empty pane, so a workspace is never empty.
- **Labels** (spike): workspace, tab and pane renames work; labels show as a
  `label` field in the list outputs and in the sidebar, and survive a session
  stop and restart. Ids do not: they change when things close or are
  recreated. Pane ids are numbered per workspace (`wF:p4`). Ids contain `:`.
- **Agent names**: `[a-z][a-z0-9_-]{0,31}`, unique among live agents,
  accepted as the target of every `agent.*` call, and cleared when the agent
  exits, is released or is replaced.
- **`agent.start {name, kind, pane_id, timeout_ms?, args[]}`** needs an
  existing pane at its interactive shell prompt. Its help says success means
  the agent was detected in that terminal and is ready for input; it waits up
  to `timeout_ms` (default 30 s). Arguments after `--` reach the agent as
  argv with no shell in between (spike: `;`, `$(…)` and quotes arrived
  literally and ran nothing).
- DES-001 limits each Herdr call to 3 s and each tool to 10 s by default.
  Tools that change something send it with `ToolHerdr::command`, and an
  unknown outcome is reported as "I sent it, but I don't have a confirmation
  yet."
- Parrot is stateless JSON over streamable HTTP (ADR-002): it answers each
  request and cannot send the client a request in the middle of a tool call.
- `start_agent` takes arguments as given, so anyone holding a valid token
  could start `claude --dangerously-skip-permissions` remotely.

**Assumption** (not an ADR): Parrot runs as a macOS LaunchAgent outside any
Herdr session, so it never needs to guard its own pane against being closed.

---

## Architecture Patterns Analysis

### Tool shape: one tool per action and kind (`create_tab`, `close_pane`, …)
> **DISCARDED**: around twenty tools crowd the assistant's tool list, and each
> repeats the same resolution and wording.

### Tool shape: one `manage` tool with an `action` field
> **DISCARDED**: one schema for very different inputs, and read-only listing
> would share a tool with closing.

### Tool shape: a few verb tools with a `kind` parameter (CHOSEN)
Seven tools, one per verb. Each verb's inputs are the same across kinds, and
`list` stays read-only.

### Names: Parrot keeps its own map of names to ids
> **DISCARDED**: ids change when things close or are recreated, and any copy
> drifts when the owner renames things by hand. Herdr's labels survive
> restarts, so Herdr is the source of truth. → ADR-007

### Targets: names only, ids banned from inputs and outputs
> **DISCARDED**: with two unlabeled panes, or a hand-made duplicate label, the
> assistant would have no way to say which one it means. Ids are accepted as
> a fallback and returned only to disambiguate.

### Targets: fuzzy matching and closest candidates on a miss
> **DISCARDED** for now: a near match invites acting on the wrong thing. On a
> miss Parrot returns every entity of that kind and the assistant chooses.

### Names: Parrot normalizes spoken names ("Front End" → `front-end`)
> **DISCARDED**: the user would hear a name they never agreed to. The
> assistant proposes the normalized form and uses it after the user agrees;
> Parrot only validates.

### Confirmation: a `confirm: true` flag on `close`
> **DISCARDED**: the assistant can send it on the first call. → ADR-005

### Confirmation: MCP elicitation
> **DISCARDED**: rmcp 3.13 supports it, but Parrot is stateless (ADR-002) and
> cannot make a server-to-client request mid-call, and voice needs a spoken
> yes, not a form. → ADR-005

### Confirmation: server-issued, single-use, short-lived codes (CHOSEN)
The first call returns a preview and a code bound to the target and to what
was shown; only a second call with that code acts, after re-checking the
target. Generic, so later dangerous actions reuse it. → ADR-005

### Agreed names in pane labels, or in both labels and agent names
> **DISCARDED**: pane labels are the panes' own names, have no `agent.*`
> targeting and survive restarts while agent names do not, so two copies
> drift. → ADR-006

### Confirmation codes for naming too
> **DISCARDED** by the owner: naming is reversible; the server instructions
> carry the rule.

### `start_agent`: refuse arguments with shell metacharacters
> **DISCARDED** after the spike: Herdr passes arguments as argv with no
> shell, so there is nothing to inject into. The deny list stays.

### `start_agent`: typed fields per provider (`model`, `effort`, …)
> **DISCARDED**: a schema per CLI that goes stale. Arguments pass through as
> given, with a configurable deny list.

---

## Chosen Approach

```
tool call (names, or a Herdr id to disambiguate)
   │
   ▼
session.snapshot (fresh, every call) ──► resolve: label → id → agent name (panes)
   │                                       none: every entity of that kind, nothing done
   │                                       several: each candidate with its id, nothing done
   │
   ├─ list: everything, or one workspace or tab
   ├─ create, rename, switch_to, name_agent: validate, one or two commands, result
   │
   ├─ close, no code:   describe what would close ─► Confirmations::issue ─► preview + code
   ├─ close, with code: Confirmations::redeem ─► fresh snapshot ─► same panes and agents, same names?
   │                       yes ─► close command      no ─► refuse, nothing closed, start over
   │
   └─ start_agent: checks (kind, name, args) ─► pane.split ─► shell ready ─► agent.start (≤ 5 s)
                     ready ─► "started"   not ready ─► "the pane is there, the agent isn't ready"
```

Parrot holds no names, ids or layout between calls (ADR-007). The only state
it keeps is pending confirmation codes, which live in memory in the running
`serve` process and are lost on restart; that only means starting the close
over.

Trade-offs accepted: a close takes two round trips through the assistant; a
target can change in the moment between the re-check and the close command;
agreed agent names do not survive an agent restart; names follow Herdr's
strict agent-name format everywhere.

---

## Components

### `mcp` (changed)
Registers the seven tools on `Parrot`, each running through
`ToolRunner::run`, and appends F6's rules to the server instructions. Holds an
`Arc<Confirmations>` created once by `serve` and shared by every request (the
stateless transport builds a handler per request, so the map cannot live in
the handler itself), and the two `start_agent` settings.

### `ToolHerdr` (changed)
Gains `command_with_timeout(method, params, limit)`: a `command` whose Herdr
call gets its own per-call limit instead of the default 3 s, for
`agent.start`, which waits up to 5 s by design.

### `workspace` (new, under `mcp`)
The seven tool bodies, one file each. Knows Herdr's method names and the
wording of results.

### `snapshot` (new, under `herdr`)
Typed `session.snapshot` result. Unknown fields are ignored, so a newer Herdr
that adds fields does not break it.

### `resolve` (new, under `mcp`)
Pure functions over a `Snapshot`: resolve a target of one kind to exactly one
entity, or describe the miss or the collision. Knows nothing about MCP.

### `confirm` (new, top level)
Generic two-step confirmation: issue a code bound to an action, a target and
a fingerprint; redeem it once. Knows nothing about Herdr or closing. → ADR-005

### `names` (new, top level)
Validates a name against the one format all names share.

### `config` (changed)
Two settings: `start_agent_kinds` and `start_agent_denied_args`.

### `speech` (changed)
New sentences for refusals and outcomes (Contracts → Results).

---

## Contracts

### Tools

Inputs are JSON objects with schemas from `schemars`: strings, except `ratio`
(a number) and `args` (a list of strings).

| Tool | Inputs | Changes Herdr | Returns |
|------|--------|---------------|---------|
| `list` | `workspace?`, `tab?` | no | Every workspace, tab, pane and agent with its label or name, id and agent status; narrowed to one workspace, or one tab of it (`tab` needs `workspace`) |
| `create` | `kind` (`workspace`\|`tab`\|`pane`), `name`; workspace: `path`; tab: `workspace`, `path?`, `pane_name?`; pane: `workspace`, `in`, `path?`, `direction?` (`right`\|`down`), `ratio?` | yes | "Created tab tests in pergamini." |
| `rename` | `kind` (`workspace`\|`tab`\|`pane`), `target`, `new_name`, `workspace` (unless kind is workspace) | yes | "Renamed tab tests to checks." |
| `switch_to` | `kind` (`workspace`\|`tab`\|`pane`\|`agent`), `target`, `workspace` (unless kind is workspace) | yes | "Pergamini is in front." |
| `close` | `kind` (`workspace`\|`tab`\|`pane`), `target`, `workspace` (unless kind is workspace), `confirmation?` | only with a valid code | First call: preview plus code. Second call: "Closed tab tests in pergamini." |
| `start_agent` | `agent_kind`, `name`, `workspace`, `in`, `path?`, `direction?`, `ratio?`, `args?` | yes | "Started backend in pergamini." or that the pane is there but the agent isn't ready |
| `name_agent` | `workspace`, `pane`, `name` | yes | "Named the agent in pane runner front-end." |

`list` is annotated `read_only_hint = true`; `close` `destructive_hint = true`.

`workspace` is required on every tool that acts inside a workspace. There is
no fallback to the focused workspace: a voice user cannot see which one that
is. The assistant fills it in from the conversation and asks when it isn't
clear. `list` is the only exception: its filters are optional.

### Name format

Workspace, tab and pane labels and agent names all follow Herdr's agent-name
rule:

```rust
/// Lowercase letters, digits, `-` and `_`, starting with a letter, at most 32 characters.
pub const NAME: &str = "^[a-z][a-z0-9_-]{0,31}$";

pub fn validate(name: &str) -> Result<(), NameError>;

pub enum NameError { Empty, BadStart, BadCharacter, TooLong }
```

Parrot validates and never rewrites a name. A name that does not match is
refused with one reason for all cases: "Names use lowercase letters, digits,
hyphens and underscores, start with a letter, and have at most 32
characters, like pergamini-logs." When the user says a name with spaces or
capitals ("pergamini logs"), the assistant proposes the normalized form
(`pergamini-logs`) and uses it after the user agrees (Server instructions).

Because names cannot contain `:` and Herdr ids always do, a target is never
both a name and an id.

### Uniqueness

| Entity | A name is unique among | Enforced by |
|--------|------------------------|-------------|
| Workspace label | all workspaces | Parrot, on create and rename |
| Tab label | the tabs of its workspace | Parrot, on create and rename |
| Pane label | the panes of its **workspace** (pane ids are numbered per workspace) | Parrot, on create and rename |
| Agent name | all live agents | Herdr (`agent.rename`, `agent.start`), and Parrot checks first |

Creating or renaming to a name already taken in its scope is refused: "There's
already a pane called runner in pergamini." Siblings are entities of the same
kind in the same scope, so a tab and a pane may share a name. Duplicates made
by hand in Herdr are not repaired; they surface as collisions.

### Target resolution

Shared by every tool. Input: the `kind`, one target string, the workspace
(when the kind lives inside one) and a fresh snapshot taken by this call. No
id is cached between calls.

1. The workspace input itself resolves first, as a target of kind workspace.
2. Candidates are only entities of the requested kind, within the workspace.
   A tab and a pane with the same label never collide.
3. Steps, all evaluated, each matching exactly (case-sensitive, since names
   are lowercase by format):
   1. the entity's label (agent kind: its agent name);
   2. the entity's Herdr id (agent kind: the id of its pane);
   3. panes only: the agent name of the agent running in the pane, when one
      runs there.
4. Exactly one entity across all steps → resolved. The same entity matched by
   two steps counts once.
5. **Collision**: more than one entity, from one step or from different steps
   (one pane's label equals another pane's agent name). Parrot picks none and
   answers with each candidate's label, Herdr id, parent tab and workspace,
   and agent:
   > Two panes in pergamini match runner: runner (id w1:p2, tab editor, agent
   > backend, working) and a pane whose agent is runner (id w1:p5, tab tests,
   > idle). Call again with the id of the one meant.
6. **Miss**: no entity. Parrot answers with every entity of that kind in the
   scope, with labels and ids:
   > There's no tab called tets in pergamini. Its tabs: editor (id w1:t1),
   > tests (id w1:t2), and an unlabeled tab (id w1:t3).
7. Nothing is changed on a collision or a miss. The assistant retries with
   the exact id, asking the user first when the conversation does not make
   the choice clear. Ids are never read aloud (Server instructions).

An id given for a workspace that does not contain it is a miss.

**Unlabeled tabs and panes** are addressed by their Herdr id from `list` or a
miss answer, a pane also by the name of the agent running in it, or the
assistant proposes a label and renames it first.

### `list`

Returns everything in the scope, in Herdr's order, one line per entity,
indented by containment. Parrot does no counting or summarizing; the
assistant summarizes when it speaks.

```
workspace pergamini (id w1)
  tab editor (id w1:t1)
    pane api (id w1:p1): claude agent backend, working
    unlabeled pane (id w1:p2): no agent
  tab tests (id w1:t2)
    pane runner (id w1:p3): claude agent with no agreed name, idle
workspace notes (id w2)
  unlabeled tab (id w2:t1)
    unlabeled pane (id w2:p1): no agent
```

- `workspace` narrows to one workspace, and `tab` to one tab of it; both
  resolve as targets (a miss or collision answers as above).
- An agent with no Herdr name is shown as "with no agreed name", which the
  server instructions tell the assistant to act on (US-03 AC-4).
- Folders are never shown. Ids are shown for the assistant, never read aloud.

### `create`

- **workspace**: `path` is required, passed as the user said it. Parrot
  expands a leading `~` to the home folder; the result must be an existing
  directory. Otherwise nothing is created: "I need the folder for the new
  workspace." or "There's no folder called pergamini under repos." (spoken by
  its last two components). Then `workspace.create {cwd, label: name,
  focus: false}`.
- **tab**: `tab.create {workspace_id, cwd?, label: name, focus: false}`, then
  `pane.rename` of the tab's first pane to `pane_name`, or to the tab's own
  label when `pane_name` is not given (a tab and a pane may share a name).
- **pane**: `in` resolves to a pane, or failing that to a tab, in the
  workspace (a tab is tried only if no pane matches); a tab means its last
  pane in snapshot order. `pane.split {target_pane_id, direction, ratio?,
  cwd?, focus: false}`, then `pane.rename` to `name`. `direction` defaults to
  `right`. `ratio`, if given, must be strictly between 0 and 1.
- **Folder**: tabs and panes start in the workspace's folder (`cwd` left out,
  so Herdr uses it); `path` overrides it for that one tab or pane, with the
  same `~` expansion and existence check.
- Every name is validated (Name format) and checked for uniqueness before
  anything is sent.
- New items are created with `focus: false`, so the assistant never steals
  focus from the owner working in the same session; `switch_to` brings them
  forward.

### `rename`

Resolves `target`, validates `new_name`, checks uniqueness in scope, then
`workspace.rename`, `tab.rename` or `pane.rename`. Agents are named with
`name_agent`, never here.

### `switch_to`

Resolves `target`, then `workspace.focus`, `tab.focus`, `pane.focus`, or
`agent.focus {target: <agent name>}`. Answers with what is now in front.

### Confirmation codes (generic)

```rust
/// Pending two-step confirmations, in memory, shared by all requests.
pub struct Confirmations { /* Mutex<HashMap<Code, Pending>>, ttl */ }

/// What was shown to the user, compared on redeem. Opaque and order-free.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint(BTreeSet<String>);

pub struct Pending<T> {
    pub action: &'static str,   // e.g. "close"
    pub target: T,              // the resolved target, with its Herdr id
    pub fingerprint: Fingerprint,
    pub expires: Instant,
}

impl Confirmations {
    pub fn new(ttl: Duration) -> Self;                 // ttl: 2 minutes
    /// Stores a pending action and returns its code.
    pub fn issue<T>(&self, action: &'static str, target: T, fingerprint: Fingerprint) -> Code;
    /// Removes the code and returns its pending action. Single use: the code is
    /// gone whatever the outcome.
    pub fn redeem<T>(&self, code: &str, action: &'static str) -> Result<Pending<T>, ConfirmError>;
}

pub enum ConfirmError {
    Unknown,   // never issued, already used, or lost in a restart
    Expired,
    WrongAction,
}
```

- A **code** is 8 lowercase letters and digits from `getrandom`, bound to one
  action and one target. It is not a secret beyond that: anyone who can call
  `close` can get a code.
- Expired entries are dropped on every `issue` and `redeem`. At most 32 codes
  are pending; issuing one more drops the oldest.
- The implementation may erase the target type (for example
  `Box<dyn Any + Send>`).

### `close`

**First call** (no `confirmation`): resolve the target, describe everything
that would close, and issue a code. Nothing is closed.

- workspace: all its tabs, panes and agents;
- tab: all its panes and agents; if it is the workspace's last tab, the
  preview says Herdr will open a new empty tab in its place;
- pane: the pane and its agent; if it is its tab's last pane, the preview
  says the tab closes too, and, if that is the workspace's last tab, that
  Herdr will open a new empty tab.

Every agent is named with its status; a working one is said as "still
working".

> Closing pane runner in pergamini also closes tab tests, its last pane. It
> closes 1 agent: backend, still working. Confirmation code: k7m2p9qa.

The **fingerprint** records which panes and agents would close and their
names, one entry per pane:
`"<pane id>|<pane label or ->|<agent kind or ->|<agent name or ->"`. Agent
status is not in it: the preview already says what is working, and a status
flip changes nothing about the decision.

**Second call** (with `confirmation`), in order:

1. `redeem` the code for action `close`. Unknown or reused: "That
   confirmation isn't valid or was already used, so nothing was closed. Ask me
   again to hear what would close." Expired: "That confirmation expired, so
   nothing was closed. …"
2. The call's `kind` and resolved target must be the code's. Otherwise:
   "That confirmation was for something else, so nothing was closed." The code
   is spent either way.
3. Take a fresh snapshot, find the target by its Herdr id, and rebuild the
   fingerprint. Gone: "It's already closed." Different (a pane or agent
   appeared, disappeared or was renamed): "That changed since I described it,
   so I closed nothing. Ask again to hear what would close now."
4. `workspace.close`, `tab.close` or `pane.close` with `command`: "Closed tab
   tests in pergamini."

Every close, of any kind, goes through these two steps. An agent is closed by
closing its pane.

### `name_agent`

1. Resolve `pane` in `workspace` (label, id, agent name). No agent runs in it:
   "There's no agent in pane runner."
2. Validate `name` (Name format).
3. Refuse a name another live agent already has: "Another agent is already
   called front-end." A `Remote` refusal from `agent.rename` for the same
   reason is said the same way.
4. `agent.rename {target: <pane id>, name}` with `command`: "Named the agent
   in pane runner front-end."

No confirmation code: the server instructions require the assistant to ask
first (ADR-006).

### `start_agent`

Checks, before anything is sent, each refused with a reason and nothing
created:

1. `agent_kind` is in `start_agent_kinds`: "I can only start claude agents."
2. `name` is valid (Name format) and free among live agents.
3. No argument is denied (Denied-argument rule).
4. `path`, if given, is an existing directory (as in `create`).
5. `workspace` and `in` resolve (as in `create` pane).

Then:

1. `pane.split` next to the resolved pane (a tab means its last pane), with
   `direction` (default `right`), `ratio?`, `cwd?` and `focus: false`. The new
   pane is not labeled; it is addressed by its agent's name.
2. Wait for the new pane's shell prompt: poll `pane.process_info` every
   100 ms, up to 1 s, until it reports a shell PID and no other foreground
   process.
3. `agent.start {name, kind, pane_id, timeout_ms: 5000, args}` with
   `command_with_timeout` and a per-call limit of 6 s. Herdr answers success
   only once the agent is detected and ready for input.
4. Answers:
   - success: "Started backend in pergamini.";
   - Herdr reports the agent not ready within 5 s, or refuses after the pane
     was made: "I made the pane in tab editor, but backend didn't start or
     isn't ready yet." (not marked as an error). The pane stays: removing it
     would be a close, which needs the user's confirmation. The assistant
     checks back with `list`;
   - unknown outcome after sending (transport timeout, unreadable reply, tool
     deadline): DES-001's "I sent it, but I don't have a confirmation yet."

The whole tool stays within the default 10 s deadline in the usual case
(snapshot, split, at most 1 s of polling, at most 6 s for `agent.start`). If
the earlier calls are slow and the deadline hits after `agent.start` went
out, the runner already answers "sent, no confirmation yet".

T4 verifies on an isolated Herdr session what `agent.start` returns when the
agent is not ready in time. Its help says success means ready; if instead it
returned at once, T4 switches to polling `agent.get` by name every 200 ms, up
to 5 s, until Herdr reports the agent, with the same answers.

**Denied-argument rule.** Each entry of `start_agent_denied_args` is either a
flag (`--yolo`) or a flag and a value separated by one space
(`--permission-mode bypassPermissions`). For matching only, each argument is
also split on whitespace. For an argument, its flag part is the text before
the first `=`, or all of it. Matching is case-sensitive. An argument list is
refused when, for some entry with flag `F`:

- the flag part is `F`, or a prefix of `F` longer than `--` (so
  `--dangerously-skip` is refused, as some CLIs accept unambiguous prefixes;
  the bare `--` never matches);
- for a flag-and-value entry `F V`, additionally the value is `V`: given as
  `flag=V`, or as the next argument.

Refusal: "I won't pass --yolo: it turns off the agent's own permission
checks." Arguments are otherwise passed as given: Herdr hands them to the
agent as argv, with no shell.

### Settings (added to DES-001's `Settings`)

```toml
# Agent kinds start_agent may launch, as Herdr names them.
start_agent_kinds = ["claude"]

# Arguments start_agent refuses: flags that turn off an agent's own permission
# checks. An entry is a flag, or a flag and its value separated by one space.
# The flag, any prefix of it, "--flag=value" and the flag followed by its
# value are all refused.
start_agent_denied_args = [
  "--dangerously-skip-permissions",
  "--permission-mode bypassPermissions",
  "--yolo",
  "--dangerously-bypass-approvals-and-sandbox",
]
```

```rust
pub struct Settings {
    // … DES-001 and DES-002 fields …
    pub start_agent_kinds: Vec<String>,        // default ["claude"]
    pub start_agent_denied_args: Vec<String>,  // default above
}
```

Both are plain settings in `config.toml` (layered as in DES-001); `init`
writes the defaults. `serve` refuses to start if an entry of either list is
empty, or a denied entry has more than one space or does not start with `--`.
An empty `start_agent_kinds` is allowed and refuses every start.

### Results

Plain text. Ids appear only in `list`, miss and collision answers, for the
assistant. Added to `speech`, not marked `isError` unless noted:

| Case | Text |
|------|------|
| miss, collision | as in Target resolution (`isError`) |
| missing or bad folder | "I need the folder for the new workspace." / "There's no folder called {last two components}." (`isError`) |
| invalid name | as in Name format (`isError`) |
| name taken in scope | "There's already a {kind} called {name} in {scope}." (`isError`) |
| bad ratio | "The ratio must be between 0 and 1, like 0.5." (`isError`) |
| close preview | as in `close`, first call |
| confirmation refused or target changed | as in `close`, second call (`isError`) |
| kind not allowed, denied argument | as in `start_agent` (`isError`) |
| pane made, agent not started or not ready | as in `start_agent` |

### Server instructions (appended to DES-001's)

Appended after DES-001's text, which already carries the rule on agreeing
agent names:

> Workspaces, tabs, panes and agents are called by their names in Herdr.
> Names use only lowercase letters, digits, hyphens and underscores, start
> with a letter and have at most 32 characters. When the user says a name
> with spaces or capitals, such as "pergamini logs", propose the normalized
> form, pergamini-logs, and use it only after the user agrees.
> Every tool that acts inside a workspace needs the workspace: take it from
> the conversation, and ask when it isn't clear. Never guess.
> Use list to see what exists. It returns everything, so summarize it
> briefly; narrow it to one workspace or tab when that is enough.
> Results may include Herdr ids such as w1:p4. Never read them aloud. When a
> name matches nothing or several things, the tool lists the candidates with
> their ids: ask the user which one they meant unless the conversation makes
> it clear, then call again with that id.
> Closing anything takes two steps. The first close call closes nothing:
> read its description aloud, including every agent still working and any
> tab that closes or is replaced, and ask the user to confirm. Only after a
> clear yes, call close again with the confirmation code it gave you. If the
> user says no, or does not answer, do nothing. Never read a code aloud, never
> reuse one, and never send a code the user did not confirm; if a code is
> refused, start over with a new first call.
> When list shows an agent with no agreed name, or before starting an agent,
> propose a name and ask; call name_agent or start_agent only after the user
> agrees or gives another. An agent that restarts loses its name: propose one
> again, perhaps its pane's name.

---

## Dependencies

None added. Codes use `getrandom` 0.4.4 (already a dependency); schemas use
`schemars` 1.2.3; the name format is checked by hand, without a regex crate.

---

## Usage Examples

A close, as the assistant sees it:

```
→ close {kind: "tab", target: "tests", workspace: "pergamini"}
← Closing tab tests in pergamini closes 2 panes and 2 agents: backend, still
  working, and a claude agent with no agreed name, idle. Confirmation code:
  k7m2p9qa.
   (assistant reads the preview aloud; user: "yes")
→ close {kind: "tab", target: "tests", workspace: "pergamini", confirmation: "k7m2p9qa"}
← Closed tab tests in pergamini.
```

A collision, then a retry by id:

```
→ switch_to {kind: "pane", target: "runner", workspace: "pergamini"}
← Two panes in pergamini match runner: runner (id w1:p2, tab editor, agent
  backend, working) and a pane whose agent is runner (id w1:p5, tab tests,
  idle). Call again with the id of the one meant.
   (assistant: "The runner pane in editor, or the runner agent in tests?" user: "the agent")
→ switch_to {kind: "pane", target: "w1:p5", workspace: "pergamini"}
← The runner agent's pane in tab tests is in front.
```

Starting an agent:

```
→ start_agent {agent_kind: "claude", name: "front-end", workspace: "pergamini",
               in: "editor", direction: "down", ratio: 0.3,
               args: ["--model", "opus"]}
← Started front-end in pergamini.
```

---

## File Structure

```
src/
  confirm.rs            # Confirmations, Fingerprint, ConfirmError (generic)
  names.rs              # validate, NameError
  config.rs             # + start_agent_kinds, start_agent_denied_args
  speech.rs             # + new sentences
  herdr/
    snapshot.rs         # Snapshot, Workspace, Tab, Pane, Agent
  mcp/
    mod.rs              # seven tools registered, instructions appended
    tool.rs             # + ToolHerdr::command_with_timeout
    resolve.rs          # target resolution, miss and collision answers (pure)
    workspace/
      list.rs
      create.rs
      rename.rs
      switch_to.rs
      close.rs
      start_agent.rs    # + denied-argument rule (pure)
      name_agent.rs
tests/
  workspace_tools.rs    # every tool against a stub Herdr
  fixtures/snapshot.json  # recorded from Herdr 0.7.5, with unlabeled and duplicate entries
```

---

## Feature

- **Card**: EPIC001-F6 (tracked in `docs/tracker.md`)
- **What it delivers**: seven tools to list, create, rename, switch to and
  close workspaces, tabs and panes, and to start and name agents, by voice.
- **Serves**: PRD-001/US-04 (AC-1 to AC-4), PRD-001/US-03 (AC-4, AC-5)
- **Depends on**: EPIC001-F1 (merged): `ToolRunner`, `ToolHerdr::command`,
  spoken errors and the server instructions. EPIC001-F4 (prompting) will
  depend on F6's agreed names.
- **Acceptance** (each tested against a stub Herdr, plus a manual check on
  live Herdr):
  - [ ] `create` makes a workspace, tab or pane that appears in Herdr with the
    given name. A workspace needs an existing folder; a pane is placed by
    direction and ratio next to a given pane. (US-04 AC-1)
  - [ ] `rename` shows the new name in Herdr, and it resolves from then on.
    (US-04 AC-2)
  - [ ] `switch_to` brings the workspace, tab, pane or agent to the front.
    (US-04 AC-3)
  - [ ] The first `close` closes nothing and names everything that would
    close, including working agents and any tab closed or replaced. Only the
    second call with a valid code closes. A missing, wrong, expired or reused
    code, or a changed target, closes nothing. (US-04 AC-4)
  - [ ] `list` shows unnamed agents. `name_agent` sets the Herdr agent name.
    The server instructions carry the naming and closing rules. (US-03 AC-4,
    AC-5)
  - [ ] `start_agent` starts only configured kinds, refuses denied args with a
    reason, creates the pane first, then starts the agent, and answers within
    the tool deadline.
  - [ ] `list` returns every workspace, tab, pane and agent with its status,
    narrowed by the optional `workspace` and `tab` filters. Names resolve by
    label, then id, then agent name; a miss or a collision changes nothing and
    lists the candidates with their ids; ids appear nowhere else.

### Tasks

#### T1: Target resolution and `list`
- **What it delivers**: the typed snapshot, name validation, target
  resolution with miss and collision answers, and the `list` tool.
- **Design sections**: Components → `snapshot`, `resolve`, `names`; Contracts
  → Name format, Uniqueness, Target resolution, `list`.
- **Acceptance**: unit tests over the recorded snapshot cover resolution by
  label, by id and by agent name (panes only), lookups limited to the
  requested kind and workspace, a collision within one step and across steps
  (no pick, every candidate with label, id, parent and agent), a miss (every
  entity of the kind), an id from another workspace, and the name format;
  `list` returns everything with no filter, one workspace or one tab with
  filters, and shows agents with no agreed name.

#### T2: `create`, `rename` and `switch_to`
- **What it delivers**: the three tools.
- **Design sections**: Contracts → `create`, `rename`, `switch_to`,
  Uniqueness.
- **Acceptance**: against a stub Herdr, each kind sends the expected methods
  and parameters through `command` with `focus: false`; a workspace with a
  missing, nonexistent or non-directory path creates nothing; `~` is
  expanded; a tab's first pane gets `pane_name` or the tab's label; a pane
  gets direction and ratio, `in` naming a tab splits its last pane, and a
  ratio outside (0, 1) is refused; an invalid name and a name taken in scope
  are refused before anything is sent; a missing `workspace` is refused;
  manual check on live Herdr: each item appears, is renamed and comes to the
  front, and a new tab or pane starts in the workspace's folder.

#### T3: Generic confirmation codes and `close`
- **What it delivers**: `confirm` and the `close` tool.
- **Design sections**: Components → `confirm`; Contracts → Confirmation codes,
  `close`.
- **Acceptance**: unit tests on `Confirmations`: a code works once, expires
  after its TTL, is refused for another action, and the 33rd pending code
  drops the oldest; against a stub Herdr: the first call sends no close
  method, names every agent with its status, and says when the tab closes
  too or a replacement tab appears; the second call closes only with a valid
  code for the same kind and target; a missing, wrong, expired, reused or
  mismatched code, or a pane or agent that appeared, disappeared or was
  renamed, sends no close method, while a status change alone does not
  block; manual check on live Herdr: closing a tab with a working agent is
  previewed, then closed after the second call, and closing the last pane of
  a workspace's last tab matches the preview.

#### T4: `start_agent`, `name_agent`, settings and server instructions
- **What it delivers**: the two tools, `ToolHerdr::command_with_timeout`,
  the two settings, and the appended server instructions.
- **Design sections**: Components → `ToolHerdr`, `config`; Contracts →
  `name_agent`, `start_agent`, Settings, Server instructions.
- **Acceptance**: what `agent.start` returns when the agent is not ready in
  time is checked on an isolated Herdr session first, and the matching branch
  is built; the denied-argument rule refuses each default entry in its plain,
  prefix, `=` and two-argument forms and in a single element with a space,
  and accepts `--model opus`, a bare `--` and arguments with spaces or
  quotes; against a stub Herdr: an unconfigured kind, a denied argument or an
  invalid or taken name creates nothing; `pane.split` comes before
  `agent.start`; an agent not ready in time leaves the pane and says so
  within the tool deadline; `name_agent` sends `agent.rename` for the agent
  in the resolved pane and refuses a pane with no agent; the handler's
  `initialize` response carries the appended instructions; manual check on
  live Herdr: a claude agent starts in a new pane with its name, and `list`
  shows it.

---

## Decisions

| Question | Decided | Why |
|----------|---------|-----|
| Design altitude? | Full document | Seven tools, a reusable confirmation mechanism and a security setting. |
| Which stories? | US-04 (all criteria) and US-03 AC-4, AC-5 | Agreed names belong with organizing; F4 keeps prompting (US-03 AC-1–AC-3, AC-6). |
| Result size cap (NFR-03)? | None in this design; NFR-03 stays open | Pagination is a possible future feature if size becomes a real problem. |
| Tool shape? | Seven verb tools with a `kind` parameter | Fewer tools than one per action and kind; clearer schemas than one `manage` tool. |
| Where do names and ids live? | In Herdr only; read fresh on every call; Parrot stores no names, ids or layout | Labels survive restarts, ids change, and a copy drifts when the owner edits by hand. → ADR-007 |
| How are targets resolved? | One string per kind: label, then Herdr id, then (panes) the running agent's name; only within the requested kind | Names are the normal way; ids disambiguate; ids contain `:` and names can't, so they never clash. |
| Ambiguous target? | Never picked; every candidate returned with label, id, parent and agent | Acting on a guess could close the wrong thing. |
| Unknown target? | Every entity of that kind returned with labels and ids; no fuzzy matching | The assistant chooses; near matches invite mistakes. |
| Are ids spoken? | Never; accepted as input, shown in `list`, miss and collision answers | Voice has no use for them; the assistant needs them to retry. |
| Is the workspace optional? | Required on every tool that acts inside one; no focused-workspace fallback; `list` filters optional | A voice user can't see which workspace is focused. |
| Positions ("tab 2")? | Not supported | Positions change as soon as something closes. |
| Name format? | `[a-z][a-z0-9_-]{0,31}` for every kind; Parrot validates, the assistant proposes the normalized form | One rule everywhere, Herdr's own; the user agrees to the exact name. |
| Name uniqueness? | Workspaces global, tabs per workspace, panes per workspace, agents global; refused on create and rename | Pane ids are numbered per workspace; hand-made duplicates surface as collisions. |
| Unlabeled tabs and panes? | By id from `list` or a miss answer, a pane by its agent's name, or labeled first | No position-based names. |
| What does `list` return? | Everything with statuses, optional `workspace` and `tab` filters; no counting in Parrot | The assistant summarizes when it speaks. |
| Where does a new workspace live? | An explicit `path` the user says; `~` expanded; must exist | No guessing or searching for project folders. |
| Folder of new tabs and panes? | The workspace's folder, unless `path` overrides it | The usual case needs no folder spoken. |
| First pane of a new tab? | Labeled `pane_name`, or the tab's label | A tab always creates a pane; it should have a name. |
| How is a new pane placed? | Split `right` (default) or `down` next to a pane, or a tab's last pane; optional initial `ratio` | Matches `pane.split`; later layout changes are F10. |
| Focus on create? | `focus: false`; `switch_to` brings things forward | The assistant never steals focus from the owner. |
| How is closing confirmed? | Server-issued, single-use code from a first call that closes nothing; re-checked on use | A flag can be sent on the first call; elicitation is impossible on a stateless server. → ADR-005 |
| What does the re-check compare? | Which panes and agents exist and their names; not status | The preview already says what is working. → ADR-005 |
| Codes? | 8 characters, 2 minutes, at most 32 pending; "don't read aloud" lives in the server instructions | Long enough to read a preview and hear an answer. |
| Which closes need it? | Every close; close kinds are workspace, tab and pane; an agent closes with its pane | "Confirmation applies before closing any agent." |
| Last pane or last tab? | The preview says the tab closes, and that Herdr opens a replacement tab when it was the last | Herdr does both (owner's test). |
| Does it prove the user said yes? | No; it forces the assistant to ask | The server cannot hear the user. |
| Where are agreed names stored? | Herdr agent names via `agent.rename`; pane labels stay the panes' own names | Unique and accepted by every `agent.*` call. → ADR-006 |
| After an agent restarts? | Its name is gone; the assistant proposes again, perhaps the pane's label | Herdr clears agent names on exit. → ADR-006 |
| Is naming confirmed by code? | No; server instructions only | Naming is reversible. |
| Which agents can be started? | Kinds in `start_agent_kinds`, default `["claude"]` | Plain config, no ADR. |
| Extra arguments? | Passed through as given; no per-provider fields; no character rule | Herdr passes them as argv with no shell (spike). |
| Permission-bypass flags? | Refused by `start_agent_denied_args`, including prefixes, `=` and two-argument forms | A token holder must not start an agent with its own checks off. |
| How long does `start_agent` wait? | `agent.start` with a 5 s readiness cap; the pane stays if the agent doesn't start | Herdr reports ready or not; 30 s would far exceed the tool deadline. |
| Moving panes between tabs? | Out of scope | `pane.move` is reported to kill the agent in the moved pane. |
| Layout control? | New US-10 and EPIC001-F10, designed later as DES-005 | Keeps F6 one feature. |
| Guarding Parrot's own pane? | Not needed | Parrot runs as a LaunchAgent outside any Herdr session (assumption). |

---

## Open Questions

- **`agent.start` when not ready (verified in T4).** The help says success
  means the agent is ready; what it returns at the 5 s timeout, and whether
  the agent keeps starting, is checked on an isolated session before T4 is
  built. Both branches are specified in `start_agent`.
- **Shell readiness (verified in T4).** The 100 ms poll of
  `pane.process_info` for up to 1 s, and Herdr's error when `agent.start`
  finds no shell prompt.
- **Replacement tab on `tab.close` (verified in T3).** The owner saw Herdr
  open a new tab when the last pane of the last tab closed; T3 confirms the
  same for `tab.close` on the last tab.

Details picked in this iteration, for the owner to confirm:

- `name_agent` takes a `pane` target (label, id or agent name) and names the
  agent running in it, so an unnamed agent is reachable.
- `switch_to` kind `agent` resolves by agent name, then by its pane's id.
- `create` pane and `start_agent`: `in` is tried as a pane first, then as a
  tab.
- `start_agent` leaves the new pane unlabeled; it is addressed by its agent's
  name.
- Matching is exact and case-sensitive, since every name is lowercase.
- `ToolHerdr::command_with_timeout` gives `agent.start` a 6 s per-call limit.

## Future ideas

Not in this design; added only if a real need appears.

- Ranking candidates by edit distance on a miss, once there are more than
  about 20 entities of a kind.
- `stop_agent`: end an agent gracefully (for example `/exit`, then wait)
  without closing its pane.
- Approval of critical actions by push notification.
- Pagination of `list`, if result size becomes a real problem (NFR-03).

---

## References

- [Herdr socket API](https://herdr.dev/tui/docs/socket-api/)
- [MCP tools: annotations](https://modelcontextprotocol.io/specification/2026-07-28/server/tools)
- [rmcp 3.13](https://docs.rs/rmcp/3.13.0)

## Related Documents

- [PRD-001](../prds/PRD-001-voice-control-for-herdr-agents.md)
- [DES-001: Foundation](DES-001-foundation.md)
- [ADR-002: streamable HTTP only](../adr/ADR-002-streamable-http-only.md)
- [ADR-005: server-issued confirmation codes](../adr/ADR-005-server-issued-confirmation-codes.md)
- [ADR-006: agreed names are Herdr agent names](../adr/ADR-006-agreed-names-are-herdr-agent-names.md)
- [ADR-007: Herdr is the source of truth](../adr/ADR-007-herdr-is-the-source-of-truth.md)
- [Research: technical notes, spikes](../research/technical-notes.md#spikes-for-workspaces-by-voice-herdr-075-2026-12-23)
- [Tracker](../tracker.md)
