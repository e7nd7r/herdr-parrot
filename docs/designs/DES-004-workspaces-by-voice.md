---
title: "DES-004: Workspaces by voice — list, create, rename, switch to and close, start and name agents"
date: 2026-12-23
status: approved          # draft -> approved -> implemented (then never edited)
iteration: 9              # bumped on each re-approval before implementation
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
  - 2026-12-23 (v3): Blind review round 2. Every entity reference names its kind (`in_kind` on `create` pane and `start_agent`); a tab whose label is its number counts as unlabeled; `ToolError` body error, a revision of DES-001's `ToolRunner` contract; folder always sent, from the workspace's first pane by default; workspace names shaped like a workspace id refused; deny list adds `--allow-dangerously-skip-permissions` and `--settings`, matches whole elements, best effort; partial `create` outcomes; second `close` looks up the pending ids in one snapshot; tab effects in the fingerprint; `agent.focus` by pane id; shell-not-ready branch and a 15 s deadline for `start_agent`; new workspace's first tab and pane take its label; Results gaps filled; reviewer-listed choices moved to Decisions
  - 2026-12-23 (v4): Blind review round 3, against the Herdr 0.7.5 source. Closing a workspace's last pane closes the workspace; a workspace's only tab is not closable, so no code is issued; closing a worktree group's main workspace previews and fingerprints every linked workspace; typed fingerprint entries; a digits-only tab label counts as unlabeled; the socket's `agent.start` returns at once, so readiness is polled (cap 10 s, `start_agent` deadline 21 s) and `command_with_timeout` is dropped; `create` gets a 15 s deadline; paths must be absolute after `~`; arguments are typed into the shell quoted, so aliases are a stated limit and control characters are refused; deny list takes single-dash entries and adds `-y` and `--allowedTools`; normalization only for new names; `ratio` is the new pane's share; workspace-id alphabet confirmed; iteration-3 picks moved to Decisions
  - 2026-12-23 (v5): Blind review round 4, final. A worktree group is every workspace sharing the main checkout's `repo_key`, linked or not; a last-pane close is sent as `workspace.close` only for a group's main workspace; `agent.start` gets `timeout_ms: 60000` while Parrot still polls for 10 s; a refused `agent.start` is a partial outcome; a failed poll call is skipped; missing `launch_pending`/`interactive_ready` mean false; control characters per `char::is_control`; `serve` refuses deny entries with `=` or a bare `-`/`--`; the second close repeats the only-tab check; iteration-4 picks moved to Decisions
  - 2026-12-24 (v6): Approved. Owner decisions on the review of T2. Folders are confined to `workspace_roots` minus `workspace_denied`, canonicalized, and the default folder is checked like a given one; `max_panes` caps `create`; `percent` (integer, the new pane's share) replaces `ratio`; inputs that belong to another kind, and unknown kinds or directions, are refused in words, never as protocol errors; checks that need no Herdr call run first and the disk is checked last; failure sentences name their cause; every sentence lives in `speech`; unlabeled panes are said by what runs in them; echoed references are capped; tools implement a `Tool` trait with a `deadline()`, and a partial `create` is logged as its own outcome; one test file per tool, with fixtures recorded by a recipe; an item never clashes with its own name; the clause on taken labels in a new workspace is dropped
  - 2026-12-24 (v7): Owner decision: `create`, `rename` and `switch_to` declare `destructive_hint = false`
  - 2026-12-25 (v8): Owner decisions on the second review of T2. One lock for `create` and `rename`, held from the snapshot to the last command, with a 10 s limit on the wait; inputs are checked before the lock and before Herdr, and one the tool does not know refuses the call; `create` gets the larger of the configured deadline and 15 s; a naming that was never sent is said as not done; blank names and references count as missing; invisible characters are replaced in echoed text; no home folder means no allowed folder; every refusal logs a reason; panics are logged first, then the process stops gracefully; recorded why a link may tell whether its target exists
  - 2026-12-25 (v9): Owner decisions on the third review of T2. Accepting connections runs in a task of its own, so a panic there also ends in a graceful stop; the log has the wait for the lock apart from the time worked; `tool_deadline_secs` is described as counted from when the tool starts working; `serve` no longer warns that `create` gets 15 s
---

# DES-004: Workspaces by voice — list, create, rename, switch to and close, start and name agents

## Overview

DES-001 gave Parrot an authenticated MCP endpoint with one diagnostic tool.
This design adds seven tools that let the user organize Herdr by voice:
`list`, `create`, `rename`, `switch_to`, `close`, `start_agent` and
`name_agent`. Things are called by their names in Herdr: workspace, tab and
pane labels and agent names. Every reference says which kind of entity it
means, so Parrot never guesses. Herdr ids are accepted as a fallback and
returned when a name is ambiguous or unknown, but never read aloud. Parrot
stores no names, ids or layout: every call reads Herdr's current state
(ADR-007). Closing anything takes two calls: the first describes exactly what
would close and hands out a short-lived code, and only a second call carrying
that code closes (ADR-005). Agreed agent names are Herdr agent names
(ADR-006).

## Goals

1. Create a workspace, tab or pane with a given name; a workspace in a folder
   the user names, a pane placed by direction and size (US-04 AC-1).
2. Rename a workspace, tab or pane, after which the new name resolves
   (US-04 AC-2).
3. Bring a workspace, tab, pane or agent to the front (US-04 AC-3).
4. Close nothing until the user has heard exactly what will close, including
   working agents, and the assistant comes back with a server-issued code
   (US-04 AC-4). → ADR-005
5. Show agents with no agreed name so the assistant proposes one, and store
   agreed names in Herdr (US-03 AC-4, AC-5). → ADR-006
6. Start a configured agent kind in a new pane, refusing, on a best-effort
   basis, arguments known to turn off the agent's own permission checks.
7. Never act on a guess: an ambiguous or unknown target does nothing and
   returns what exists.

## Non-Goals

- **Arranging panes** (EPIC001-F10, US-10, designed later as DES-005):
  resizing (`layout.set_split_ratio`, `pane.resize`), swapping (`pane.swap`),
  repositioning inside a tab (no direct Herdr call; needs a spike on
  `layout.export` and `layout.apply`), moving a pane to another tab (refused
  while an agent runs in it, because `pane.move` is reported to kill the agent
  in the moved pane), and zoom (`pane.zoom`). A pane's initial size at
  creation is in scope.
- Reordering workspaces and tabs, and saved layouts (still deferred in
  PRD-001).
- A per-tool size cap on results (NFR-03 stays open) and pagination.
- Proving that the user said yes. The confirmation flow forces the assistant
  to ask; it cannot hear the answer.
- A guarantee that no started agent runs without its permission checks: the
  deny list is best effort.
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
- **Labels in the schema**: a tab's `label` is a required string, and a tab
  nobody named carries its current position as its label (`"1"`, `"2"`),
  which differs from its stable `number` once an earlier tab closes (label
  `"2"`, number 3). Only a pane's `label` is optional. Workspaces have no
  folder field, even when created with a `cwd`, and carry `worktree`
  (`repo_key`, `is_linked_worktree`).
- **A pane's folder**: `cwd` follows `cd` in its shell, as `foreground_cwd`
  does. When the folder is deleted, `cwd` keeps the old path and
  `foreground_cwd` is null; when it is moved, both show the new path. A
  workspace created without `cwd` started in the folder of the focused
  workspace's pane. A `cwd` that does not exist is not refused: Herdr
  silently starts the pane in the home folder.
- **What runs in a pane**: `pane.process_info {pane_id}` returns
  `process_info` with `shell_pid`, `foreground_process_group_id` and
  `foreground_processes` (`pid`, `name`, `argv0`, `argv`, `cmdline`, `cwd`).
  At an idle prompt the only foreground process is the shell itself.
- Creating: `workspace.create {cwd?, label?, focus?}` (which also creates a
  first tab and pane), `tab.create {workspace_id?, cwd?, label?, focus?}`
  (which also creates the tab's first pane),
  `pane.split {target_pane_id?, workspace_id?, direction: right|down, ratio?, cwd?, focus?}`,
  where `ratio` is the share of the existing (target) pane, clamped to
  0.1–0.9. Without `cwd`, Herdr's `new_cwd` setting decides the folder (by default
  the source pane's or workspace's, but it may be `home`, `current` or a fixed
  path), so the result depends on the user's Herdr config.
- Renaming: `workspace.rename {workspace_id, label}`,
  `tab.rename {tab_id, label}`, `pane.rename {pane_id, label}`,
  `agent.rename {target, name}`.
- Focusing: `workspace.focus`, `tab.focus`, `pane.focus`, `agent.focus {target}`.
  `agent.*` targets accept an agent name or a pane id, the latter also for an
  agent with no name.
- Closing: `workspace.close`, `tab.close`, `pane.close`.
  - Closing the last pane of a tab closes the tab; closing the last pane of
    a workspace's last tab closes the workspace.
  - `tab.close` on a workspace's only tab is refused (`tab_close_failed`).
  - `workspace.close` on a main checkout (`is_linked_worktree` false) whose
    `repo_key` is shared by two or more workspaces closes **every** workspace
    with that `repo_key`, linked or not, with no extra confirmation. Two main
    checkouts can be in one group, because any non-linked workspace can be the
    source of a worktree. Closing such a workspace's last pane reaches the
    same group; there Herdr may answer `confirmation_required` and open its
    own dialog in the terminal.
  - Herdr can refuse `agent.start` outright, for example `agent_pane_busy`
    (it checks the shell again), `agent_name_taken` or
    `unsupported_agent_kind`. Its reply leaves out `launch_pending` and
    `interactive_ready` when they are false.
  - When the session has no workspace left, Herdr creates a fresh default
    workspace. That, not a replacement tab, is the empty tab the last-pane
    spike saw.
- **Labels** (spike): workspace, tab and pane renames work; labels show as a
  `label` field in the list outputs and in the sidebar, and survive a session
  stop and restart. Ids do not: they change when things close or are
  recreated.
- **Ids**: workspace ids are bare: `w` followed by characters from
  `123456789ABCDEFGHJKMNPQRSTVWXYZ0`, such as `wA` or `wF`, never lowercase
  letters. Tab and pane ids carry their workspace and a `:`, such as `wF:t1`
  and `wF:p4`. Pane ids are numbered per workspace.
- **Agent names**: `[a-z][a-z0-9_-]{0,31}`, unique among live agents,
  accepted as the target of every `agent.*` call, and cleared when the agent
  exits, is released or is replaced.
- **`agent.start {name, kind, pane_id, timeout_ms?, args[]}`** needs an
  existing pane at its interactive shell prompt. Over the socket it types the
  command into the pane and answers at once with `launch_pending: true`; the
  wait for readiness in the CLI's help is a loop in the CLI itself. The CLI's
  rules: ready when `interactive_ready` is true; failed when `launch_pending`
  is false and the agent isn't ready, or when its name is gone. Readiness
  never comes before Herdr's 3 s settle delay. At `timeout_ms` Herdr clears
  the agent's name even if the agent comes up later. `blocked` counts as
  ready, so an agent stopped at a prompt (such as folder trust) reports
  ready.
- **Arguments** are typed into the pane's interactive shell as a command
  line with each argument quoted (spike: `;`, `$(…)` and quotes arrived
  literally and ran nothing). The shell still expands aliases and functions
  for the command name. Herdr refuses arguments containing control
  characters such as newlines.
- `claude --help` also offers `--allow-dangerously-skip-permissions`,
  `--settings <file-or-json>`, whose inline JSON can set a permission mode,
  and `--allowedTools`, which can pre-approve all of Bash. Gemini's help
  gives `-y` as the short form of `--yolo`.
- DES-001 limits each Herdr call to 3 s and each tool to 10 s by default, and
  lets a tool declare its own longer deadline. Tools that change something
  send it with `ToolHerdr::command`, and an unknown outcome is reported as "I
  sent it, but I don't have a confirmation yet." `ToolRunner::run` takes a
  body returning `Result<String, HerdrError>`, so a body cannot yet refuse in
  its own words.
- Labels made by hand in Herdr, or that Herdr derives from a folder, may hold
  spaces and capitals.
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

### Targets: infer the kind ("try a pane, then a tab")
> **DISCARDED**: a tab and its first pane often share a label, so the
> inferred kind silently picks the wrong one. Every reference names its kind.

### Targets: fuzzy matching and closest candidates on a miss
> **DISCARDED** for now: a near match invites acting on the wrong thing. On a
> miss Parrot returns every entity of that kind and the assistant chooses.

### Names: Parrot normalizes spoken names ("Front End" → `front-end`)
> **DISCARDED**: the user would hear a name they never agreed to. The
> assistant proposes the normalized form and uses it after the user agrees;
> Parrot only validates.

### Folder: leave `cwd` out and let Herdr choose
> **DISCARDED**: Herdr's `new_cwd` setting may pick the home folder, the
> current one or a fixed path. Parrot always sends the folder.

### Folder: any existing directory
> **DISCARDED** by the owner in v6: opening a shell in a folder is not
> neutral, because prompts and tools such as direnv act on what is in it.
> Folders are confined to configured roots.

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
> **DISCARDED** after the spike: Herdr types the command into the shell with
> each argument quoted, so metacharacters arrive literally. The deny list
> stays; control characters, which Herdr refuses anyway, are checked first.

### `start_agent`: split arguments on spaces before matching the deny list
> **DISCARDED**: each element is quoted as one argument, so `"--yolo foo"`
> never becomes a `--yolo` flag, so splitting blocks nothing real and refuses harmless values
> like `--append-system-prompt "never use --yolo"`.

### `start_agent`: trust the socket's `agent.start` reply as "started"
> **DISCARDED**: it answers at once with `launch_pending: true`, before
> anything has started. Parrot polls for readiness as Herdr's CLI does.

### Closing the main workspace of a worktree group: refuse
> **DISCARDED** by the owner: the preview lists and fingerprints every
> workspace of the group that closes with it, so the user hears all of it.

### `start_agent`: typed fields per provider (`model`, `effort`, …)
> **DISCARDED**: a schema per CLI that goes stale. Arguments pass through as
> given, with a configurable deny list.

---

## Chosen Approach

```
tool call (kind + name, or kind + Herdr id to disambiguate)
   │
   ▼
session.snapshot (fresh, every call) ──► resolve within the kind: label → id → agent name (panes)
   │                                       none: every entity of that kind, nothing done
   │                                       several: each candidate with its id, nothing done
   │
   ├─ list: everything, or one workspace or tab
   ├─ create, rename, switch_to, name_agent: validate, one or more commands, result
   │
   ├─ close, no code:   describe what would close ─► Confirmations::issue ─► preview + code
   ├─ close, with code: Confirmations::redeem ─► one snapshot ─► pending id present, same fingerprint,
   │                       call names the same target? yes ─► close     no ─► refuse, start over
   │
   └─ start_agent: checks (kind, name, args) ─► pane.split ─► shell ready? ─► agent.start ─► poll (≤ 10 s)
                     ready ─► "started"   not ready ─► "the pane is there, the agent isn't ready"
```

Parrot holds no names, ids or layout between calls (ADR-007). The only state
it keeps is pending confirmation codes, which live in memory in the running
`serve` process and are lost on restart; that only means starting the close
over.

Trade-offs accepted: a close takes two round trips through the assistant; a
target can change in the moment between the re-check and the close command;
agreed agent names do not survive an agent restart; names follow Herdr's
strict agent-name format for everything Parrot creates or renames; the deny
list is best effort and cannot see shell aliases.

---

## Components

### `ToolRunner` (changed; revises DES-001's contract)
`run` takes a `Tool` and returns its worded result. A tool fails with a
`ToolError`, so it can refuse in its own words. A refusal is definite: it is
never reported as "I sent it". A tool may have its own deadline (`create` at
least 15 s, `start_agent` 21 s) and may report a partial outcome, which is
logged as such. It checks a tool's inputs before anything else, and runs
`create` and `rename` one at a time. → Contracts → `ToolError`, One change at
a time

### `mcp` (changed)
Combines the routers of its modules on `Parrot`: each module registers its
own tools, and each tool runs through `ToolRunner`. Appends F6's rules to the server instructions. Holds an `Arc<Confirmations>`
created once by `serve` and shared by every request (the stateless transport
builds a handler per request, so the map cannot live in the handler itself),
the workspace limits (roots, denied folders, pane cap) and the two
`start_agent` settings.

### `workspace` (new, under `mcp`)
The seven tools, one file per tool, plus internal helpers, registered by its
own router. Knows Herdr's method names and decides *which* result a call has;
`speech` owns *how it's said*. Each tool first turns its raw input into one
validated request type, which holds only what applies to its kind; only
validated requests reach the code that sends to Herdr.

### `snapshot` (new, under `herdr`)
Typed `session.snapshot` result, including each workspace's `worktree`.
Unknown fields are ignored, so a newer Herdr that adds fields does not break
it. Knows when a label counts as unlabeled.

### `resolve` (new, under `mcp`)
Pure functions over a `Snapshot`: resolve a reference of one kind to exactly
one entity, or describe the miss or the collision. Knows nothing about MCP.

### `confirm` (new, top level)
Generic two-step confirmation: issue a code bound to an action, a target and
a fingerprint; redeem it once. Knows nothing about Herdr or closing. → ADR-005

### `names` (new, top level)
Validates a new name against the one format all names Parrot sets share,
and refuses workspace names shaped like a workspace id.

### `config` (changed)
Five settings: `workspace_roots`, `workspace_denied`, `max_panes`,
`start_agent_kinds` and `start_agent_denied_args`.

### `speech` (changed)
Holds every sentence Parrot answers with, as constants or, for those that
take values, functions with typed parameters (Contracts → Results).

---

## Contracts

### `ToolError` (revision of DES-001's `ToolRunner` contract)

DES-001 defines `ToolRunner::run` over `Result<String, HerdrError>`. This
design revises that contract; DES-001 is left as approved, and this section
is the current contract:

```rust
/// Why a tool body did not succeed.
#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    /// A Herdr call failed; worded and classified as in DES-001.
    #[error(transparent)]
    Herdr(#[from] HerdrError),
    /// The tool refused, in a sentence ready to say. Definite: nothing more
    /// was or will be sent for this call. `reason` is a few fixed words for the
    /// log, such as "name taken".
    #[error("{sentence}")]
    Refused { reason: &'static str, sentence: String },
}

/// What a tool that did not fail achieved, in a sentence ready to say.
pub enum Done {
    /// Everything that was asked.
    Full(String),
    /// Something was made or changed, but not all of it.
    Partial(String),
}

/// One tool: its name, its deadline and what it does.
pub trait Tool {
    const NAME: &'static str;
    /// Whether no other such tool may run meanwhile (`create` and `rename`).
    const ONE_AT_A_TIME: bool = false;
    /// The inputs once checked.
    type Request: Send;

    /// How long it may take once it is its turn. `usual` is the configured
    /// deadline.
    fn deadline(&self, usual: Duration) -> Duration { usual }

    /// Checks the inputs alone, before anything else.
    fn check(&self) -> Result<Self::Request, ToolError>;

    fn run(self, request: Self::Request, herdr: ToolHerdr)
        -> impl Future<Output = Result<Done, ToolError>> + Send;
}

impl ToolRunner {
    /// Runs `tool` within its own deadline.
    pub async fn run(&self, tool: impl Tool) -> CallToolResult;
}
```

- `Ok(Done::Full(text))`: success with `text`, logged with outcome `ok`.
- `Ok(Done::Partial(text))`: also a success for the client, so the assistant
  does not retry, but logged with outcome `partial`, so it cannot be mistaken
  for a full one.
- Every tool answers within its deadline even when each Herdr call takes the
  longest its timeout allows. A deadline is not a tool input.
- `Err(ToolError::Herdr(e))`: exactly DES-001's rules, including "I sent it,
  but I don't have a confirmation yet" for an unknown outcome after a command
  started.
- `Err(ToolError::Refused { reason, sentence })`: an `isError` result with
  `sentence`, logged with outcome `refused` and the `reason` (the sentence is
  not logged, because it can repeat text from outside), whatever `command_started` says. A body that
  refuses after a command went out has already accounted for that command in
  its sentence.
- `?` on a `HerdrError` still works through `From`. `parrot_status` says what
  it said before.

### One change at a time

Calls run concurrently, so two could both see that a name is free, or that
there is room for one more pane, and both act on it. One lock, shared by every
request, prevents that:

- `create` and `rename` hold it from before the snapshot until their last
  command. Every check that needs Herdr's state or the disk, and the change
  that relies on it, happen under the same hold.
- The function that takes the lock also releases it, and never hands it out.
  The lock is not reentrant, so nothing that runs under it may ask for it.
- `list`, `switch_to` and `parrot_status` do not take it.
- The wait does not count against the tool's deadline, which starts once the
  lock is held; otherwise a call could be cut off half-way through creating
  something.
- The wait is at most 10 s. Then the call is refused with nothing sent:
  "Parrot is busy with another change, so I did nothing. Try again in a
  moment."
- The log line of a `create` or `rename` has the wait as `waited_ms`, apart
  from `duration_ms`, the time the tool worked, so a slow Herdr can be told
  from a wait. Other tools have no `waited_ms`.

One lock per workspace would not do, because the pane cap and workspace names
belong to the whole session.

### Panics

Every panic goes to the log, whether or not something catches it, even when it
happens while the log is being written. If the server cannot go on, it logs
that first, then ends as it does on SIGTERM: no new connections, 5 s for the
requests in flight, the control socket removed. The process then exits with an
error, so launchd starts it again.

The loop that accepts connections and the control socket each run in a task of
their own, so a panic in either leaves the requests in flight running and
takes this path.

### Tools

Inputs are JSON objects with schemas from `schemars`: strings, except
`percent` (an integer) and `args` (a list of strings). `percent` is the
**new pane's** share of the split, from 10 to 90 inclusive (30 makes a small
pane). Herdr's ratio is the existing pane's share, so Parrot sends
`(100 - percent) / 100`, subtracting in integers so that the value is exact.
A value outside 10–90 is refused. Every reference to an entity names its
kind: either by its field (`workspace`, `tab`, `pane`) or by a required kind
field next to it (`kind` with `target`, `in_kind` with `in`).

| Tool | Inputs | Changes Herdr | Returns |
|------|--------|---------------|---------|
| `list` | `workspace?`, `tab?` (needs `workspace`) | no | Every workspace, tab, pane and agent with its label or name, id and agent status; narrowed to one workspace, or one tab of it |
| `create` | `kind` (`workspace`\|`tab`\|`pane`), `name`; workspace: `path`; tab: `workspace`, `path?`, `pane_name?`; pane: `workspace`, `in_kind` (`tab`\|`pane`), `in`, `path?`, `direction?` (`right`\|`down`), `percent?` | yes | "Created tab tests in pergamini." or a partial outcome. Own deadline: at least 15 s |
| `rename` | `kind` (`workspace`\|`tab`\|`pane`), `target`, `new_name`, `workspace` (unless kind is workspace) | yes | "Renamed tab tests to checks." |
| `switch_to` | `kind` (`workspace`\|`tab`\|`pane`\|`agent`), `target`, `workspace` (unless kind is workspace) | yes | "Pergamini is in front." |
| `close` | `kind` (`workspace`\|`tab`\|`pane`), `target`, `workspace` (unless kind is workspace), `confirmation?` | only with a valid code | First call: preview plus code (or, for a workspace's only tab, an offer to close the workspace instead, with no code). Second call: "Closed tab tests in pergamini." |
| `start_agent` | `agent_kind`, `name`, `workspace`, `in_kind` (`tab`\|`pane`), `in`, `path?`, `direction?`, `percent?`, `args?` | yes | "Started backend in pergamini, idle." or that the pane is there but the agent isn't ready or didn't start. Own deadline: 21 s |
| `name_agent` | `workspace`, `pane`, `name` | yes | "Named the agent in pane runner front-end." |

`list` is annotated `read_only_hint = true`; `close` `destructive_hint = true`.
`create`, `rename` and `switch_to` are annotated `destructive_hint = false`:
none of them removes anything. Without the hint a client has to assume that a
tool may be destructive, and `close` would not stand out.

Inputs that depend on `kind` are optional in the schema and checked by
Parrot, which refuses a missing one in words (Results). An input that does
not apply to the kind is refused too, never ignored, and before anything is
sent: "A tab doesn't take a percent." This holds for `create` (`percent`,
`direction`, `in` and `in_kind` on a workspace or tab, `pane_name` on a
workspace or pane, `workspace` when the kind is workspace), `rename` and
`switch_to`. An unknown kind or direction, or a value of the wrong type, is
refused in words as well (Results).

An input the tool does not know at all refuses the whole call, by name:
"create doesn't take cwd." This holds for `list`, `create`, `rename` and
`switch_to`, even when the extra input is harmless: a refusal is better than a
success for something other than what was asked. Their schemas list the known
inputs and say `additionalProperties: false`.

The order is fixed. First every check on the inputs themselves (unknown,
missing, wrong type, not taken by that kind, bad name or path text), before
the lock and before Herdr is asked anything. Then, under the lock for `create`
and `rename`, the checks that need Herdr's state, and last the disk (Folders).
Only when all of them pass is the first command sent.

`workspace` is required on every tool that acts inside a workspace. There is
no fallback to the focused workspace: a voice user cannot see which one that
is. The assistant fills it in from the conversation and asks when it isn't
clear. `list` is the only exception: its filters are optional.

### Name format

Every name Parrot sets (workspace, tab and pane labels and agent names, on
create and rename) follows Herdr's agent-name rule:

```rust
/// Lowercase letters, digits, `-` and `_`, starting with a letter, at most 32 characters.
pub const NAME: &str = "^[a-z][a-z0-9_-]{0,31}$";

pub fn validate(name: &str) -> Result<(), NameError>;
/// As `validate`, and also refuses the shape of a workspace id.
pub fn validate_workspace(name: &str) -> Result<(), NameError>;

pub enum NameError { Empty, BadStart, BadCharacter, TooLong, LooksLikeId }
```

Nothing is created or renamed without a name, even though Herdr allows it: a
missing, empty or blank one is refused with the other input checks.

Parrot validates and never rewrites a name. A new name that does not match
is refused: "Names use lowercase letters, digits, hyphens and underscores,
start with a letter, and have at most 32 characters, like pergamini-logs."
When the user says a new name with spaces or capitals ("pergamini logs"),
the assistant proposes the normalized form (`pergamini-logs`) and uses it
after the user agrees (Server instructions).

Existing things are referred to by their exact name as `list` shows it,
which may not follow the format: a label made by hand or derived by Herdr
from a folder can hold spaces and capitals. References are never validated
against the format, only matched. An empty or blank reference counts as
missing.

**Names and ids never clash.** Tab and pane ids contain `:`, which new names
cannot. Workspace ids are bare: `w` followed by characters from
`123456789ABCDEFGHJKMNPQRSTVWXYZ0`, with no lowercase letters. So the only
shape a new name could share with a workspace id is `w` followed by digits
only (`w1`); `validate_workspace` refuses it: "That name looks like a
workspace id; pick another, like w1-api." A hand-made label shaped like a
Herdr id of its kind (a workspace label like `wA`, a tab or pane label like
`wA:t1`) is left out of label matching, as an unlabeled tab is, so the id
always reaches its entity.

### Unlabeled entities

- A **pane** is unlabeled when its `label` is missing or empty.
- A **tab** is unlabeled when its `label` is made only of digits. Herdr
  gives a tab nobody named its current position as label, which differs
  from its `number` once an earlier tab closes (label `"2"`, number 3).
  Valid names start with a letter, so no name is lost.
- A **workspace** label counts as unlabeled when it is missing, empty, or
  has the shape of a workspace id (above). The same holds for a tab or pane
  label shaped like a tab or pane id.

Unlabeled entities are shown as "unlabeled tab" or "unlabeled pane" and are
left out of label matching, so a number never works as a name. They are
addressed by their Herdr id from `list` or a miss answer, a pane also by the
name of the agent running in it, or the assistant proposes a label and
renames it first.

Outside `list`, miss and collision answers, which show ids, an unlabeled
entity is said by its kind and context. A pane gets the most useful context
there is, in this order:

1. the agent with a name that runs in it: "the backend agent's pane";
2. the process running in it, from `pane.process_info`, and where it is: "the
   pane running `npm run dev` in tab logs of workspace blog". A shell waiting
   at its prompt does not count;
3. its folder: "the pane in ~/repos/blog, in tab logs";
4. "an unlabeled pane in tab logs".

Commands and folders are capped like references (Results).

### Uniqueness

| Entity | A name is unique among | Enforced by |
|--------|------------------------|-------------|
| Workspace label | all workspaces of the Herdr session Parrot is connected to | Parrot, on create and rename |
| Tab label | the tabs of its workspace | Parrot, on create and rename |
| Pane label | the panes of its **workspace** (pane ids are numbered per workspace) | Parrot, on create and rename |
| Agent name | all live agents | Herdr (`agent.rename`, `agent.start`), and Parrot checks first |

Creating or renaming to a name the user gave that is already taken in its
scope is refused: "There's already a pane called runner in pergamini." For a
workspace the session is the scope, so none is named: "There's already a
workspace called notes." An item never clashes with itself: renaming it to
its own name is allowed. A
label Parrot defaults on its own (a new tab's first pane named after the
tab) that is already taken is not refused: the entity is left
unlabeled and the result says so. Siblings are entities of the same kind in
the same scope, so a tab and a pane may share a name. Duplicates made by hand
in Herdr are not repaired; they surface as collisions.

### Target resolution

Shared by every tool. Input: the kind (always given by the caller, never
inferred), one reference string, the workspace (when the kind lives inside
one) and a fresh snapshot taken by this call. No id is cached between calls.

1. The workspace input itself resolves first, as a reference of kind
   workspace.
2. Candidates are only entities of the given kind, within the workspace.
   A tab and a pane with the same label never collide.
3. Steps, all evaluated, each matching exactly and case-sensitively, against
   the name as `list` shows it:
   1. the entity's label, unless it counts as unlabeled (agent kind: its
      agent name);
   2. the entity's Herdr id (agent kind: the id of its pane);
   3. panes only: the agent name of the agent running in the pane, when one
      runs there.
4. Exactly one entity across all steps → resolved. The same entity matched by
   two steps counts once.
5. **Collision**: more than one entity, from one step or from different steps
   (one pane's label equals another pane's agent name). Parrot picks none and
   refuses with each candidate's label, Herdr id, parent tab and workspace,
   and agent:
   > Two panes in pergamini match runner: runner (id wA:p2, tab editor, agent
   > backend, working) and a pane whose agent is runner (id wA:p5, tab tests,
   > idle). Call again with the id of the one meant.
6. **Miss**: no entity. Parrot refuses with every entity of that kind in the
   scope, with labels and ids:
   > There's no tab called tets in pergamini. Its tabs: editor (id wA:t1),
   > tests (id wA:t2), and an unlabeled tab (id wA:t3).
7. Nothing is changed on a collision or a miss. The assistant retries with
   the exact id, asking the user first when the conversation does not make
   the choice clear. Ids are never read aloud (Server instructions).

An id given for a workspace that does not contain it is a miss.

### `list`

Returns everything in the scope, in Herdr's order, one line per entity,
indented by containment. Parrot does no counting or summarizing; the
assistant summarizes when it speaks.

```
workspace pergamini (id wA)
  tab editor (id wA:t1)
    pane api (id wA:p1): claude agent backend, working
    unlabeled pane (id wA:p2): no agent
  tab tests (id wA:t2)
    pane runner (id wA:p3): claude agent with no agreed name, idle
workspace notes (id wB)
  unlabeled tab (id wB:t1)
    unlabeled pane (id wB:p1): no agent
```

- `workspace` narrows to one workspace, and `tab` to one tab of it; both
  resolve as references (a miss or collision answers as above).
- An agent with no Herdr name is shown as "with no agreed name", which the
  server instructions tell the assistant to act on (US-03 AC-4).
- Folders are never shown. Ids are shown for the assistant, never read aloud.

### Folders

Parrot always sends `cwd`; it never relies on Herdr's `new_cwd` setting.

- **Where things may start**: in `workspace_roots` and what is under them,
  except `workspace_denied` and what is under those (Settings). A denied
  folder wins over a root. Both lists are resolved at each check, so a folder
  created or relinked later, or written through a link, is still covered.
  Without a home folder the default allows nothing.
- **Given folder** (`path`): a leading `~` means the home folder. `~name`,
  another user's home, is not supported: "Use ~ alone for your home folder."
- **Checks on the text**, before any Herdr call and without echoing the
  path: a control character (`char::is_control`), "That path has characters
  that aren't valid."; longer than `PATH_MAX`, "That path is too long."; not
  absolute once `~` is expanded, because Parrot and Herdr run in different
  folders, "Give me the full folder, like ~/repos/pergamini."
- **Checks on the disk**, last: after the workspace, the pane to split, the
  names and the pane cap, so that a call that could create nothing says
  nothing about the disk. The path is canonicalized (`..` and symlinks
  resolved), compared with the roots and the denied folders, and must be a
  directory. The **canonical** path is what Parrot sends, so what was checked
  is what is used.
- **Outside**: a path outside the roots, or denied, gets one fixed sentence,
  "I can't use that folder; it's outside the ones Parrot may open things
  in.", whether or not it exists. One exception is accepted: a link inside the
  roots tells whether its outside target exists, because a dangling one is
  said to be missing. Hiding it would protect nothing, since whoever holds the
  token can already open a pane and look around the whole system, and would
  make the sentence less clear.
- **Disk errors name their cause**: it doesn't exist, or is not a directory
  ("There's no folder called pergamini under repos.", spoken by its last two
  components); Parrot has no permission, which includes a macOS privacy
  refusal, and the user has to grant it; or anything else, "I can't open that
  folder." The path and the original error are logged, and the error's text
  is appended for the assistant as "Detail: …".
- **The home folder** is never said by its path, which holds the account
  name: "There's no folder called blog in your home folder."
- **Workspace's folder** (tabs, panes and `start_agent` without `path`):
  Herdr reports no folder for a workspace, so it is the `cwd` of the
  workspace's first pane (first tab, then first pane, in snapshot order),
  never `foreground_cwd`. It goes through the same checks as a given path,
  because it follows `cd` and may since have been deleted or be outside the
  roots. If it is missing or fails one, nothing is created: "I can't tell
  pergamini's folder; tell me which folder to use."

### `create`

- **workspace**: `path` is required ("I need the folder for the new
  workspace."). The name is checked with `validate_workspace`. Then
  `workspace.create {cwd, label: name, focus: false}`, then `tab.rename` of
  its first tab and `pane.rename` of its first pane to the workspace's label.
  A new workspace holds nothing else, so that label can never be taken in
  their scope.
- **tab**: `tab.create {workspace_id, cwd, label: name, focus: false}`, then
  `pane.rename` of the tab's first pane to `pane_name`, or to the tab's own
  label when `pane_name` is not given. A `pane_name` the user gave that is
  taken refuses the whole call before anything is sent; a defaulted one that
  is taken leaves the pane unlabeled, and the result says so.
- **pane**: `in` resolves as a reference of kind `in_kind`: a pane, or a tab,
  which means its last pane in snapshot order. A tab with no panes is refused:
  "Tab logs has no panes, so there's nothing to split." `pane.split
  {target_pane_id, direction, ratio: (100 - percent) / 100?, cwd,
  focus: false}`, then `pane.rename` to
  `name`. `direction` defaults to `right`.
- Every name is validated (Name format) and checked for uniqueness before
  anything is sent.
- **Pane cap**: when the snapshot already holds `max_panes` panes, nothing
  is created: "There are already 128 panes; close some first." Each pane
  takes a pseudo-terminal, of which macOS allows 511 in all.
- `create`'s deadline is the larger of `tool_deadline_secs` and 15 s: a new
  workspace takes four Herdr calls (snapshot, create, two renames), which
  can exceed 10 s, and the partial outcome must not be lost to a deadline.
- New items are created with `focus: false`, so the assistant never steals
  focus from the owner working in the same session; `switch_to` brings them
  forward.
- **Partial outcome**: the first command creates the item and the renames
  follow. If a rename fails after the item exists, the result says what
  exists, not a plain failure, so the assistant does not retry and make a
  second one:
  - refused by Herdr, or never sent because the connection failed: "I made tab tests in pergamini, but couldn't name its first
    pane."; "I made the pane next to api, but couldn't name it runner."
  - Herdr gone: "I made tab tests in pergamini, but Herdr stopped responding
    before I could name its first pane."
  - unknown outcome: "I made tab tests in pergamini; naming its first pane
    was sent, but I don't have a confirmation yet."
  These are success results (not `isError`), since the item was made, and are
  logged as partial. Each failed naming is also logged with its method, the
  id, the label, what it was for, whether it may have worked, and the cause.

### `rename`

Validates `new_name` (`validate_workspace` for kind workspace), so a bad name
is refused without asking Herdr for anything; then, one call at a time, takes
the snapshot, resolves `target` as kind `kind`, checks uniqueness in scope, and sends
`workspace.rename`, `tab.rename` or `pane.rename`. Agents are named with
`name_agent`, never here, and the refusal says so.

### `switch_to`

Resolves `target` as kind `kind`, then `workspace.focus`, `tab.focus`,
`pane.focus`, or `agent.focus {target: <pane id>}`. The agent's pane id is
always sent, so an agent with no name works too. Answers with what is now in
front.

### Confirmation codes (generic)

```rust
/// Pending two-step confirmations, in memory, shared by all requests.
pub struct Confirmations { /* Mutex<HashMap<Code, Pending>>, ttl */ }

/// What was shown to the user, compared on redeem: an order-free set of
/// typed entries, each action defining its own entry type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint<E: Ord>(BTreeSet<E>);

pub struct Pending<T, E: Ord> {
    pub action: &'static str,   // e.g. "close"
    pub target: T,              // the resolved target, with its Herdr id
    pub fingerprint: Fingerprint<E>,
    pub expires: Instant,
}

impl Confirmations {
    pub fn new(ttl: Duration) -> Self;                 // ttl: 2 minutes
    /// Stores a pending action and returns its code.
    pub fn issue<T, E: Ord>(&self, action: &'static str, target: T, fingerprint: Fingerprint<E>) -> Code;
    /// Removes the code and returns its pending action. Single use: the code is
    /// gone whatever the outcome.
    pub fn redeem<T, E: Ord>(&self, code: &str, action: &'static str) -> Result<Pending<T, E>, ConfirmError>;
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
- The implementation may erase the target and entry types (for example
  `Box<dyn Any + Send>`).

### `close`

**What closes.** Herdr's rules decide what a close takes with it, and the
preview says all of it:

- **workspace**: all its tabs, panes and agents. If it is a main checkout
  (its `worktree.is_linked_worktree` is false) and two or more workspaces
  share its `worktree.repo_key`, every one of them closes too, whatever its
  own `is_linked_worktree` says, with all their tabs, panes and agents.
- **tab**: all its panes and agents. If it is the workspace's **only** tab,
  Herdr refuses to close it (below).
- **pane**: the pane and its agent. If it is its tab's last pane, the tab
  closes too. If that tab is also the workspace's last tab, the **workspace**
  closes, and with it its worktree group if it is a group's main checkout.

**The workspace's only tab.** The first call issues no code and closes
nothing; it answers, as a refusal: "Tests is pergamini's only tab, and Herdr
won't close it on its own. Should I close workspace pergamini instead?" If
the user agrees, the assistant starts a normal close of kind workspace,
which has its own preview and code.

**First call** (no `confirmation`): resolve the target, describe everything
that would close, and issue a code. Nothing is closed. Every agent is named
with its status; a working one is said as "still working". Every workspace
that closes is named.

> Closing pane runner in pergamini also closes tab tests, its last pane. It
> closes 1 agent: backend, still working. Confirmation code: k7m2p9qa.

> Closing pane shell in notes also closes workspace notes, because it is its
> last pane. It closes no agents. Confirmation code: 3hx8w2np.

> Closing workspace pergamini also closes workspaces pergamini-2,
> pergamini-fix and pergamini-docs, which share its repository. It closes 3
> agents: backend, still working; fixer, idle; and docs, idle. Confirmation
> code: q4t7m1za.

The **fingerprint** records what the preview described, except statuses, as
typed entries:

```rust
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum CloseItem {
    Pane { id: String, label: Option<String>, agent: Option<AgentShown> },
    ClosesTab { id: String },          // a pane close takes its tab with it
    ClosesWorkspace { id: String },    // a pane close takes its workspace, or a
                                       // workspace closes with its group
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct AgentShown { kind: String, name: Option<String> }
```

It holds one `Pane` per pane that would close, in every workspace that
closes, plus the tab and workspace effects. Agent status is not in it: the
preview already says what is working, and a status flip changes nothing
about the decision. Typed entries cannot be confused by a label that holds a
separator.

**Second call** (with `confirmation`), using one fresh snapshot throughout:

1. `redeem` the code for action `close`. Unknown or reused: "That
   confirmation isn't valid or was already used, so nothing was closed. Ask me
   again to hear what would close." Expired: "That confirmation expired, so
   nothing was closed. …" The code is spent from here on, whatever happens.
2. Take one snapshot and look up the pending target's Herdr id in it.
   Absent: "It's already closed."
3. Rebuild the fingerprint from the same snapshot. Different (a pane, agent
   or group workspace appeared, disappeared or was renamed, or the tab or
   workspace effects changed): "That changed since I described it, so I
   closed nothing. Ask again to hear what would close now."
4. Resolve the call's `kind`, `workspace` and `target` in the same snapshot.
   Not the pending id (including a miss or collision): "That confirmation was
   for something else, so nothing was closed."
5. For a tab, repeat the only-tab check on the same snapshot: if its other
   tabs were closed since the preview, close nothing and give the same offer
   to close the workspace instead.
6. Close with `command`: `workspace.close`, `tab.close` or `pane.close`. A
   last-pane close is sent as `workspace.close` only when the closing
   workspace is the main checkout of a group of two or more, so Herdr's own
   terminal dialog is never opened; otherwise it is sent as `pane.close`,
   which, if a tab or agent appears in the moment before the command, closes
   only the agreed pane. "Closed tab tests in pergamini."

Every close, of any kind, goes through these two steps. An agent is closed by
closing its pane.

### `name_agent`

1. Resolve `pane` in `workspace` (kind pane: label, id, agent name). No agent
   runs in it: "There's no agent in pane runner."
2. Validate `name` (Name format).
3. Refuse a name another live agent already has: "Another agent is already
   called front-end." A `Remote` refusal from `agent.rename` for the same
   reason is said the same way.
4. `agent.rename {target: <pane id>, name}` with `command`: "Named the agent
   in pane runner front-end."

No confirmation code: the server instructions require the assistant to ask
first (ADR-006).

### `start_agent`

Runs with its own deadline of 21 s: the worst case of
its steps is 3 s snapshot, 3 s split, 1 s shell wait, 3 s for the
`agent.start` call and 10 s of polling, with 1 s of margin. In the usual
case it answers in 4 to 6 seconds, since readiness never comes before
Herdr's 3 s settle delay.

Checks, before anything is sent, each refused with a reason and nothing
created:

1. `agent_kind` is in `start_agent_kinds`: "I can only start claude agents."
2. `name` is valid (Name format) and free among live agents.
3. No argument contains a control character (`char::is_control`, the same
   check Herdr makes), which Herdr would refuse after the pane was made: "I can't pass an argument with
   a line break or other control character."
4. No argument is denied (Denied-argument rule).
5. `percent` is from 10 to 90, and a given `path` passes the checks on its
   text.
6. `workspace`, and `in` as kind `in_kind`, resolve, and Herdr holds fewer
   than `max_panes` panes.
7. The folder passes the checks on the disk: `path` or the workspace's folder
   (Folders).

Then:

1. `pane.split` next to the resolved pane (a tab means its last pane), with
   `direction` (default `right`), `ratio: (100 - percent) / 100?`, `cwd` and
   `focus: false`. The new pane is not labeled; it is addressed by its
   agent's name.
2. Wait for the new pane's shell prompt: poll `pane.process_info` every
   100 ms, with 1 s in total for the whole wait (each poll included), until
   it reports a shell PID and no other foreground process.
3. **Shell not ready after 1 s**: `agent.start` is not sent. Answer: "I made
   the pane in tab editor, but its shell wasn't ready, so backend didn't
   start." (not `isError`).
4. Otherwise `agent.start {name, kind, pane_id, timeout_ms: 60000, args}`
   with `command`. Herdr types the command and answers at once with
   `launch_pending: true`; this is not yet a start. `timeout_ms` is longer
   than Parrot's 10 s wait, so a slow start, or an agent that goes straight
   to `working` on a prompt in `args`, keeps its agreed name; the cost is
   that the name stays reserved for up to a minute if the command never
   starts.
5. Poll `agent.get {target: name}` every 250 ms, for at most 10 s from the
   `agent.start` reply (the loop as a whole is bounded, each call included),
   following Herdr's CLI:
   - **ready**: `interactive_ready` is true;
   - **failed**: `launch_pending` is false and the agent isn't ready, or the
     name is gone (`agent.get` finds no such agent).
   - A missing `launch_pending` or `interactive_ready` counts as false, as
     Herdr leaves them out when false.
   - A poll call that times out or fails without a definite answer is
     skipped, and polling carries on until the cap.
6. Answers:
   - ready: "Started backend in pergamini, idle." The agent's status is
     always included, because `blocked` counts as ready on 0.7.5: "Started
     backend in pergamini; it's waiting for you, maybe at a prompt." (not
     `isError`);
   - failed, or Herdr refused `agent.start` itself (a `Remote` error such as
     `agent_pane_busy`, `agent_name_taken` or `unsupported_agent_kind`): "I
     made the pane in tab editor, but backend didn't start." (a partial
     outcome, not `isError`);
   - 10 s without either: "I started backend in tab editor, but it isn't
     ready yet; check with list." (not `isError`). Herdr keeps the name for
     up to a minute while the agent comes up;
   - unknown outcome of the `agent.start` call itself (transport timeout,
     unreadable reply): DES-001's "I sent it, but I don't have a confirmation
     yet."
   In every case the pane stays: removing it would be a close, which needs
   the user's confirmation. The assistant checks back with `list`.

A failure of `pane.split` itself follows DES-001's rules (nothing made, or
sent but unconfirmed).

**Denied-argument rule.** Best effort: it refuses the flags it lists and
cannot guarantee that no other way to turn off an agent's checks exists. In
particular, Herdr types the command into the user's interactive shell, which
expands aliases and functions: with `alias claude='claude
--dangerously-skip-permissions'` in the shell config, every start skips the
checks and Parrot cannot see it.

Each entry of `start_agent_denied_args` is a long flag (`--yolo`), a long
flag and a value separated by one space (`--permission-mode
bypassPermissions`), or a short flag (`-y`). Arguments are matched as whole
elements, never split. For an element, its flag part is the text before the
first `=`, or all of it. Matching is case-sensitive.

- **Short entry** `S`: refused when an element's flag part is exactly `S`
  (no prefix rule).
- **Long entry** with flag `F`: refused when an element's flag part is `F`,
  or a prefix of `F` longer than `--` (some CLIs accept unambiguous
  prefixes; a bare `--` never matches), and, for a flag-and-value entry
  `F V`, the value is `V`, given in the same element as `flag=V` or as the
  next element.

Refusal: "I won't pass --yolo: it can turn off or change the agent's
permission checks." Arguments are otherwise passed as given: Herdr types
them into the shell with each one quoted.

### Settings (added to DES-001's `Settings`)

```toml
# Folders where workspaces, tabs and panes may start, with all they contain.
workspace_roots = ["~"]

# Folders inside those where nothing may start. They win over workspace_roots.
workspace_denied = ["~/.ssh"]

# Most panes Herdr may hold before create refuses to add another.
max_panes = 128

# Agent kinds start_agent may launch, as Herdr names them.
start_agent_kinds = ["claude"]

# Arguments start_agent refuses, best effort: flags known to turn off or
# change an agent's own permission checks. Shell aliases are not seen. An
# entry is a long flag, a long flag and its value separated by one space, or a
# short flag. Each argument is matched whole: for a long flag, the flag, any
# prefix of it, "--flag=value", and the flag followed by its value are
# refused; a short flag is matched exactly.
start_agent_denied_args = [
  "--dangerously-skip-permissions",
  "--allow-dangerously-skip-permissions",
  "--permission-mode bypassPermissions",
  "--settings",                          # inline JSON can set a permission mode
  "--allowedTools",                      # can pre-approve all of Bash
  "--allowed-tools",
  "--yolo",
  "-y",
  "--dangerously-bypass-approvals-and-sandbox",
]
```

```rust
pub struct Settings {
    // … DES-001 and DES-002 fields …
    pub workspace_roots: Vec<String>,          // default ["~"]
    pub workspace_denied: Vec<String>,         // default ["~/.ssh"]
    pub max_panes: usize,                      // default 128
    pub start_agent_kinds: Vec<String>,        // default ["claude"]
    pub start_agent_denied_args: Vec<String>,  // default above
}
```

All are plain settings in `config.toml` (layered as in DES-001); `init`
writes the defaults. DES-001's `tool_deadline_secs` is now described there as
the time limit of a tool, counted from when it starts working.

An entry of `workspace_roots` or `workspace_denied` is `~`, starts with `~/`,
or is absolute; `serve` refuses to start with any other, and with a
`max_panes` of 0. An empty `workspace_roots` is allowed and refuses every
folder.

`serve` also refuses to start if an entry of either `start_agent` list is
empty, or a denied entry has more than one space, does not start with `-`,
is a bare `-` or `--`, is a short flag (single `-`) with a value, or contains
`=`, which could never match: "Write --permission-mode=bypassPermissions as
--permission-mode bypassPermissions in start_agent_denied_args."
An empty `start_agent_kinds` is allowed and refuses every start.

### Results

Plain text. DES-001's Tool results contract says results carry no ids; this
design makes one exception: `list`, miss and collision results include Herdr
ids, for the assistant to retry with, and the server instructions forbid
reading them aloud. Refusals are `ToolError::Refused` (`isError`), the rest
are successes. The rules:

- All sentences live in one set, in `speech`. Each one matches the actual
  outcome or error it reports; the sentences here are examples of the rules,
  not the full list.
- No tool input ever produces an invalid-params error, which the user would
  hear as a broken server. Every bad value is refused in a sentence that
  works spoken aloud.
- A failure sentence names its cause: Herdr refused it, Herdr isn't running
  or stopped responding, or the folder can't be opened. "Herdr sent an answer
  Parrot couldn't read" is only for a reply that can't be parsed.
- A partial outcome is a success, and its sentence always says, unambiguously,
  what was created, what failed, and what is uncertain (sent but
  unconfirmed), so the assistant never retries and duplicates something.
- Items without a label are said by their kind and context (Unlabeled
  entities).
- Everything echoed from the input (`target`, `in`, `workspace`, path
  components, the name of an unknown input) is cut at 64 characters, then "…".
  Control characters, line and paragraph separators and format characters,
  such as U+2028 and U+202E, are replaced with spaces.


| Case | Text | Kind |
|------|------|------|
| miss, collision | as in Target resolution | refused |
| missing `workspace` | "Which workspace? I need it for that." | refused |
| missing `in` or `in_kind` | "Next to which tab or pane? Tell me which, and whether it's a tab or a pane." | refused |
| `list` with `tab` but no `workspace` | "Which workspace is that tab in?" | refused |
| other missing input for the kind (`path`, `target`, …) | "I need the {input} for that." | refused |
| input of another kind | "A tab doesn't take a percent." | refused |
| input the tool does not know | "create doesn't take cwd." | refused |
| another change took over 10 s | "Parrot is busy with another change, so I did nothing. Try again in a moment." | refused |
| unknown kind or direction | The valid values: "Kind can be workspace, tab or pane."; "Direction can be right or down." | refused |
| `rename` of an agent | "Agents are named with name_agent, not rename." | refused |
| missing, bad, outside or unreadable folder, unknown workspace folder | as in Folders | refused |
| invalid name, id-shaped workspace name | as in Name format | refused |
| name taken in scope | "There's already a {kind} called {name} in {scope}."; for a workspace, "There's already a workspace called {name}." | refused |
| relative path | as in Folders | refused |
| `percent` out of range | in words, with the range | refused |
| too many panes, tab with no panes | as in `create` | refused |
| defaulted label taken | appended to the success: "Its first pane is unlabeled, because runner is taken in pergamini." | success |
| partial `create` | as in `create` | success |
| close preview | as in `close`, first call | success |
| a workspace's only tab | as in `close` (offer to close the workspace) | refused |
| confirmation refused, target gone or changed | as in `close`, second call | refused |
| kind not allowed, control character, denied argument | as in `start_agent` | refused |
| started (with status), pane made but shell not ready, agent failed, `agent.start` refused by Herdr, or not ready in 10 s | as in `start_agent` | success |

### Server instructions (appended to DES-001's)

Appended after DES-001's text, which already carries the rule on agreeing
agent names:

> Workspaces, tabs, panes and agents are called by their names in Herdr.
> To refer to something that exists, use its name exactly as list shows it.
> New names, when creating or renaming, use only lowercase letters, digits,
> hyphens and underscores, start with a letter and have at most 32
> characters. When the user says a new name with spaces or capitals, such as
> "pergamini logs", propose the normalized form, pergamini-logs, and use it
> only after the user agrees.
> Always say which kind of thing you mean, a workspace, tab, pane or agent;
> ask the user when it isn't clear.
> Every tool that acts inside a workspace needs the workspace: take it from
> the conversation, and ask when it isn't clear. Never guess.
> Use list to see what exists. It returns everything, so summarize it
> briefly; narrow it to one workspace or tab when that is enough.
> Results may include Herdr ids such as wA:p4. Never read them aloud. When a
> name matches nothing or several things, the tool lists the candidates with
> their ids: ask the user which one they meant unless the conversation makes
> it clear, then call again with that id.
> Closing anything takes two steps. The first close call closes nothing:
> read its description aloud, including every agent still working and every
> tab or workspace that closes with it, and ask the user to confirm. Only after a
> clear yes, call close again with the confirmation code it gave you. If the
> user says no, or does not answer, do nothing. Never read a code aloud, never
> reuse one, and never send a code the user did not confirm; if a code is
> refused, start over with a new first call. If close says a tab is its
> workspace's only tab, ask whether to close the workspace instead, and only
> if the user agrees, start a close of that workspace.
> After start_agent, tell the user the agent's state as the tool reports it;
> if it is waiting at a prompt or not ready yet, say so.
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
← Two panes in pergamini match runner: runner (id wA:p2, tab editor, agent
  backend, working) and a pane whose agent is runner (id wA:p5, tab tests,
  idle). Call again with the id of the one meant.
   (assistant: "The runner pane in editor, or the runner agent in tests?" user: "the agent")
→ switch_to {kind: "pane", target: "wA:p5", workspace: "pergamini"}
← The runner agent's pane in tab tests is in front.
```

Starting an agent in a small pane (30% of the height) below a tab's last
pane:

```
→ start_agent {agent_kind: "claude", name: "front-end", workspace: "pergamini",
               in_kind: "tab", in: "editor", direction: "down", percent: 30,
               args: ["--model", "opus"]}
← Started front-end in pergamini, idle.
```

---

## File Structure

```
src/
  confirm.rs            # Confirmations, Fingerprint, ConfirmError (generic)
  names.rs              # validate, validate_workspace, NameError
  config.rs             # + workspace_roots, workspace_denied, max_panes, start_agent_kinds, start_agent_denied_args
  speech.rs             # every sentence Parrot answers with
  herdr/
    snapshot.rs         # Snapshot, Workspace, Tab, Pane, Agent; unlabeled rules
  mcp/
    mod.rs              # combines the modules' routers, instructions appended
    tool.rs             # Tool, Done, ToolError; ToolRunner
    status.rs           # parrot_status as a Tool
    resolve.rs          # target resolution, miss and collision answers (pure)
    workspace/          # one file per tool, plus internal helpers
      mod.rs            # registers the tools in its own router
      list.rs
      create.rs
      rename.rs
      switch_to.rs
      close.rs
      start_agent.rs    # + denied-argument rule (pure)
      name_agent.rs
tests/
  list.rs               # one file per tool, each against a stub Herdr
  create.rs
  rename.rs
  switch_to.rs          # and so on for the other tools
  common/mod.rs         # shared setup
  fixtures/             # Herdr's real replies, recorded from a throwaway Herdr
                        # by `just update-snapshots`; rerun when Herdr is
                        # upgraded, and a changed reply fails the tests
    workspace_create.json, tab_create.json, pane_split.json
    process_running.json, process_idle.json
    snapshot.json         # recorded from Herdr 0.7.5: unlabeled panes, digit-labelled
                          # tabs (label 2, number 3), duplicate labels, hand-made
                          # labels with spaces, a worktree group
```

Unit tests stay next to the code they test, in each source file.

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
    given name. A workspace needs an existing folder inside the allowed
    roots; a pane is placed by direction and percent next to a given pane, or next to a given tab's last
    pane. (US-04 AC-1)
  - [ ] `rename` shows the new name in Herdr, and it resolves from then on.
    (US-04 AC-2)
  - [ ] `switch_to` brings the workspace, tab, pane or agent to the front.
    (US-04 AC-3)
  - [ ] The first `close` closes nothing and names everything that would
    close, including working agents and any tab or workspace that closes
    with it, and refuses a workspace's only tab with no code. Only the
    second call with a valid code closes. A missing, wrong, expired or reused
    code, or a changed target, closes nothing. (US-04 AC-4)
  - [ ] `list` shows unnamed agents. `name_agent` sets the Herdr agent name.
    The server instructions carry the naming and closing rules. (US-03 AC-4,
    AC-5)
  - [ ] `start_agent` starts only configured kinds, refuses denied args with a
    reason, creates the pane first, then starts the agent, polls until it is
    ready or failed, and answers within its deadline.
  - [ ] `list` returns every workspace, tab, pane and agent with its status,
    narrowed by the optional `workspace` and `tab` filters. Every reference
    names its kind; names resolve by label, then id, then agent name; a miss
    or a collision changes nothing and lists the candidates with their ids;
    ids appear nowhere else.

### Tasks

#### T1: Tool errors, target resolution and `list`
- **What it delivers**: `ToolError` and the revised `ToolRunner` with
  deadlines per tool, the typed snapshot, name validation, target
  resolution with miss and collision answers, and the `list` tool.
- **Design sections**: Components → `ToolRunner`, `snapshot`, `resolve`,
  `names`; Contracts → `ToolError`, Name format, Unlabeled entities,
  Uniqueness, Target resolution, `list`.
- **Acceptance**: a `Refused` result is `isError` with its sentence and is
  never reported as "I sent it", even after a command started, while
  `Herdr` errors keep DES-001's behaviour and `parrot_status` answers as
  before; a tool's own deadline replaces the usual one; unit tests over the
  recorded snapshot cover resolution by label, by id and by agent name
  (panes only), lookups limited to the given kind and workspace, a collision
  within one step and across steps (no pick, every candidate with label, id,
  parent and agent), a miss (every entity of the kind), an id from another
  workspace, a digit-labelled tab including one with label `"2"` and number
  3 (unlabeled, not matched by `"2"`), a hand-made label shaped like an id
  (not matched by label; the id still resolves), a hand-made label with
  spaces and capitals matched exactly, the name format, and
  `validate_workspace` refusing `w1`; `list` returns everything with no
  filter, one workspace or one tab with filters, and shows agents with no
  agreed name.

#### T2: `create`, `rename` and `switch_to`
- **What it delivers**: the three tools, the folder rules and the workspace
  settings.
- **Design sections**: Components → `config`; Contracts → Settings, Results,
  Folders, `create`, `rename`, `switch_to`,
  Uniqueness.
- **Acceptance**: against a stub Herdr, each kind sends the expected methods
  and parameters through `command`, with `focus: false` and an explicit
  canonical `cwd`; a tab or pane without `path` gets the `cwd` of the
  workspace's first pane, and one whose `cwd` is unknown, deleted or outside
  the roots creates nothing; a missing, relative, nonexistent, non-directory,
  denied or outside path, one that leaves the roots through `..` or a
  symlink, one with a control character and one that is too long create
  nothing; with an unknown workspace the disk is not touched; `~` is
  expanded and `~name` refused; at `max_panes` panes nothing is created; a new workspace's first tab and pane get
  its label, and a new tab's first pane gets `pane_name` or the tab's label;
  a defaulted label that is taken leaves the entity unlabeled and says so,
  while a taken `pane_name` the user gave is refused; `in_kind: tab` splits
  the tab's last pane even when a pane has the tab's label, and `in_kind:
  pane` splits that pane; `percent` 10, 30 and 90 are sent as 0.9, 0.7 and
  0.1, and a value outside 10–90 is refused; an invalid name, an id-shaped workspace name and a name
  taken in scope are refused before anything is sent; a missing `workspace`,
  `in` or `in_kind`, an input of another kind, and an unknown kind or
  direction are refused in words; renaming an item to its own name works; a rename failing after the item was
  made gives the partial outcome, also when the Herdr calls are slow, within
  `create`'s deadline, which is the larger of the configured one and 15 s; a
  naming that was never sent is not said to be sent; an unknown input next to
  valid ones is refused in words and Herdr receives nothing; parallel `create`
  calls never pass `max_panes` nor repeat a name, of two parallel `rename`
  calls to one name only one succeeds, a call that waits over 10 s sends
  nothing, and one with a bad input is refused without waiting; the log has
  the wait apart from the work; after a panic while accepting connections the
  error is logged first and the requests in flight finish; every tool answers within its deadline when each
  Herdr call takes the longest its timeout allows; `switch_to` an agent with no name sends
  `agent.focus` with its pane id; manual check on live Herdr: each item
  appears, is renamed and comes to the front, a new tab or pane starts in
  the workspace's folder, and a pane made with `percent: 30` takes about 30%.

#### T3: Generic confirmation codes and `close`
- **What it delivers**: `confirm` and the `close` tool.
- **Design sections**: Components → `confirm`; Contracts → Confirmation codes,
  `close`.
- **Acceptance**: unit tests on `Confirmations`: a code works once, expires
  after its TTL, is refused for another action, and the 33rd pending code
  drops the oldest; against a stub Herdr: the first call sends no close
  method, names every agent with its status, and says when the tab or the
  workspace closes too; a workspace's only tab issues no code and offers to
  close the workspace, on the first call and again on the second when the
  other tabs were closed since the preview; closing the main workspace of a
  worktree group (in the fixture, with a second main-checkout workspace and
  linked ones sharing its `repo_key`) names every workspace of the group and
  its agents, linked or not, directly and through the main workspace's last
  pane, and the fingerprint covers them;
  the second call closes only with a valid code for the same kind, workspace
  and target; a missing, wrong, expired, reused or mismatched code, a target
  closed since the preview ("already closed"), a pane, agent or group
  workspace that appeared, disappeared or was renamed, or a sibling pane
  closed by hand so that the tab would now close too, sends no close method,
  while a status change alone does not block; a last-pane close sends
  `workspace.close` only for a group's main workspace and `pane.close`
  otherwise; the second call takes exactly
  one snapshot; manual check on an isolated Herdr session with two
  workspaces: closing a tab with a working agent is previewed, then closed
  after the second call, and closing a workspace's last pane closes that
  workspace as previewed, with no replacement tab.

#### T4: `start_agent`, `name_agent`, settings and server instructions
- **What it delivers**: the two tools, the two settings, and the appended
  server instructions.
- **Design sections**: Components → `config`; Contracts → Folders,
  `name_agent`, `start_agent`, Settings, Server instructions.
- **Acceptance**: the denied-argument rule refuses each default long entry in
  its plain, prefix, `=` and two-element forms, refuses `--settings` with any
  value, refuses `-y` and `-y=true` but not `-yv`,
  and accepts `--model opus`, a bare `--`, arguments with spaces or quotes,
  and `--append-system-prompt "never use --yolo"`; `serve` accepts a short
  entry and refuses a short entry with a value, an entry containing `=`
  (naming the space form), and a bare `-` or `--`; against a stub Herdr: an
  unconfigured kind, a denied argument, an argument with a newline or a
  U+0085 control character, an invalid or taken name or an unknown folder
  creates nothing; `pane.split`
  comes before `agent.start` with an explicit `cwd`; a shell not ready after
  1 s sends no `agent.start` and says so; after `agent.start` answers
  `launch_pending`, polling reports ready (with the agent's status, including
  `blocked`), failed (`launch_pending` false or missing and not ready, or
  the name gone), or not ready after 10 s, always within the 21 s deadline;
  `agent.start` is sent with `timeout_ms: 60000`; a `Remote` refusal of
  `agent.start` (`agent_pane_busy`, `agent_name_taken`,
  `unsupported_agent_kind`) gives the partial outcome, not an error; a poll
  call that times out is skipped and polling continues; `name_agent` sends `agent.rename` for the agent in the
  resolved pane and refuses a pane with no agent; the handler's `initialize`
  response carries the appended instructions; manual check on an isolated
  Herdr session: a claude agent starts in a new pane with its name, the
  answer comes after Herdr reports it ready, and `list` shows it.

---

## Decisions

| Question | Decided | Why |
|----------|---------|-----|
| Design altitude? | Full document | Seven tools, a reusable confirmation mechanism and a security setting. |
| Which stories? | US-04 (all criteria) and US-03 AC-4, AC-5 | Agreed names belong with organizing; F4 keeps prompting (US-03 AC-1–AC-3, AC-6). |
| Layout control? | New US-10 with draft criteria, and EPIC001-F10, designed later as DES-005 | Keeps F6 one feature. |
| Result size cap (NFR-03)? | None in this design; NFR-03 stays open | Pagination is a possible future feature if size becomes a real problem. |
| Tool shape? | Seven verb tools with a `kind` parameter | Fewer tools than one per action and kind; clearer schemas than one `manage` tool. |
| How do tools refuse? | `ToolError { Herdr, Refused }`; a refusal is definite, never "I sent it"; revises DES-001's `ToolRunner` contract | Misses, collisions and invalid names are neither successes nor Herdr errors. |
| Calls at the same time? | One lock for `create` and `rename`, from the snapshot to the last command; the wait has its own 10 s limit | Otherwise several calls pass the same check. A lock per workspace misses the session-wide rules; a queue that tracks pending operations is more than this needs. |
| Inputs a tool does not know? | The whole call is refused, by name, before anything else | Ignoring them reports success for something else. |
| Tool deadlines? | Default 10 s; `create` the larger of that and 15 s; `start_agent` 21 s, each from its `Tool::deadline` | Each covers its worst case, so a deadline never fires mid-way and loses a partial outcome. |
| Where do names and ids live? | In Herdr only; read fresh on every call; Parrot stores no names, ids or layout | Labels survive restarts, ids change, and a copy drifts when the owner edits by hand. → ADR-007 |
| Is the kind of a reference inferred? | Never; every reference names its kind (`kind`, `in_kind`, or a field named after the kind) | A tab and its first pane often share a label. |
| How are targets resolved? | Within the given kind: label, then Herdr id, then (panes only, when an agent runs there) the agent's name | Names are the normal way; ids disambiguate. |
| Matching? | Exact and case-sensitive, against the name as `list` shows it | Existing names may not follow the format; normalizing them would miss. |
| Ambiguous target? | Never picked; every candidate returned with label, id, parent and agent | Acting on a guess could close the wrong thing. |
| Unknown target? | Every entity of that kind returned with labels and ids; no fuzzy matching | The assistant chooses; near matches invite mistakes. |
| Are ids spoken? | Never; accepted as input, shown in `list`, miss and collision answers (an exception to DES-001's "no ids") | Voice has no use for them; the assistant needs them to retry. |
| Is the workspace optional? | Required on every tool that acts inside one; no focused-workspace fallback; `list` filters optional | A voice user can't see which workspace is focused. |
| Positions ("tab 2")? | Not supported; a tab label made only of digits counts as unlabeled | Herdr labels unnamed tabs with their current position, which shifts when a tab closes. |
| Name format? | `[a-z][a-z0-9_-]{0,31}` for names Parrot sets; Parrot validates, the assistant proposes the normalized form for new names only | One rule, Herdr's own; the user agrees to the exact name. |
| Workspace names like ids? | Refused (`w` followed by digits); hand-made labels shaped like an id of their kind are left out of label matching | Workspace ids are `w` plus `123456789ABCDEFGHJKMNPQRSTVWXYZ0`, with no `:`; the id must always reach its entity. |
| Name uniqueness? | Workspaces global, tabs per workspace, panes per workspace, agents global; a given name that is taken is refused | Pane ids are numbered per workspace; hand-made duplicates surface as collisions. |
| A defaulted label that is taken? | The entity stays unlabeled and the result says so | The user never said that name; refusing would block a valid request. |
| Unlabeled tabs and panes? | By id from `list` or a miss answer, a pane by its agent's name, or labeled first | No position-based names. |
| What does `list` return? | Everything with statuses, optional `workspace` and `tab` filters; no counting in Parrot | The assistant summarizes when it speaks. |
| Where does a new workspace live? | An explicit `path` the user says; `~` expanded; must then be absolute, exist and be inside the allowed roots | No guessing; Parrot and Herdr run in different folders, so relative paths are ambiguous. |
| Folder of new tabs, panes and agents? | Always sent: `path`, else the `cwd` of the workspace's first pane, through the same checks; refused if that is unknown or fails them | Herdr's `new_cwd` setting may pick another folder, and Herdr reports none for the workspace itself; better to ask than guess. |
| A link that tells whether its outside target exists? | Accepted, with clear sentences | Whoever holds the token can already browse the system from a pane. |
| Which folders are allowed? | `workspace_roots` (default the home folder) minus `workspace_denied` (default `~/.ssh`); canonicalized, and the canonical path is sent | A shell acts on the folder it starts in; what was checked must be what is used. |
| When is the disk checked? | Last, after everything Herdr can answer | A call that could create nothing must not tell which folders exist. |
| How many panes? | `create` refuses at `max_panes`, default 128 | A looping client could use up macOS's 511 pseudo-terminals. |
| Inputs of another kind, unknown kinds or directions? | Refused in words | Ignoring them reports success for something else; a protocol error sounds like a broken server. |
| Renaming something to its own name? | Allowed | An item never clashes with itself. |
| First tab and pane of a new workspace? | Take the workspace's label | Everything created by voice has a name. |
| First pane of a new tab? | `pane_name`, or the tab's label | A tab always creates a pane; it should have a name. |
| How is a new pane placed? | Split `right` (default) or `down` next to a pane, or a tab's last pane (`in_kind`) | Matches `pane.split`; later layout changes are F10. |
| What does `percent` mean? | The new pane's share, an integer from 10 to 90; Parrot sends `(100 - percent) / 100` | "A small pane below" maps to a small number, a percentage is natural by voice and has no rounding error; Herdr's ratio is the existing pane's share and clamps to 0.1–0.9. |
| A rename that fails after `create` made the item? | Reported as partial, not as a failure, with its cause, and logged as partial; an unknown outcome as made but unconfirmed | A retry would be refused or make a second item. |
| Focus on create? | `focus: false`; `switch_to` brings things forward | The assistant never steals focus from the owner. |
| How is an agent focused? | `agent.focus` with its pane id | Works for agents with no name. |
| How is closing confirmed? | Server-issued, single-use code from a first call that closes nothing; re-checked on use | A flag can be sent on the first call; elicitation is impossible on a stateless server. → ADR-005 |
| What does the re-check compare? | Typed entries: panes and agents that would close, with labels, agent kinds and names, and the tab and workspace effects; not status | The preview already says what is working; the effects are part of what the user heard. → ADR-005 |
| Order of the second call? | Redeem, then one snapshot: pending id present, fingerprint equal, call names that same id | Gives "already closed" and "changed" answers instead of a miss. |
| Codes? | 8 characters, 2 minutes, at most 32 pending; "don't read aloud" lives in the server instructions | Long enough to read a preview and hear an answer. |
| Which closes need it? | Every close; close kinds are workspace, tab and pane; an agent closes with its pane | "Confirmation applies before closing any agent." |
| Last pane of a tab, or of a workspace? | The preview says the tab closes; for a workspace's last pane, that the workspace closes | Herdr closes the workspace (0.7.5 source); the user must hear it. |
| Which command closes a workspace's last pane? | `workspace.close` only when the workspace is the main checkout of a group of two or more; `pane.close` otherwise | Avoids Herdr's terminal dialog for a group; elsewhere `pane.close` limits the damage if something appears in the moment before the command. |
| A workspace's only tab? | No code; the tool offers to close the workspace instead, and the assistant starts a normal workspace close if the user agrees; checked again on the second call | Herdr refuses `tab.close` on the last tab. |
| Worktree groups? | Closing a main checkout whose `repo_key` two or more workspaces share (directly or through its last pane) previews and fingerprints every workspace with that key, linked or not, and its agents | Herdr closes them all with it, with no extra confirmation. → ADR-005 |
| Does it prove the user said yes? | No; it forces the assistant to ask | The server cannot hear the user. |
| Where are agreed names stored? | Herdr agent names via `agent.rename`; pane labels stay the panes' own names | Unique and accepted by every `agent.*` call. → ADR-006 |
| How is an agent named? | `name_agent` takes a `pane` reference and names the agent in it | Reaches agents with no name. |
| `switch_to` kind agent? | Agent name, then the id of its pane | The pane id reaches an agent with no name. |
| After an agent restarts? | Its name is gone; the assistant proposes again, perhaps the pane's label | Herdr clears agent names on exit. → ADR-006 |
| Is naming confirmed by code? | No; server instructions only | Naming is reversible. |
| Which agents can be started? | Kinds in `start_agent_kinds`, default `["claude"]` | Plain config, no ADR. |
| Extra arguments? | Passed through as given; no per-provider fields; control characters refused before anything is made | Herdr types them into the shell, each quoted (spike), and refuses control characters itself. |
| Permission-bypass flags? | Refused by `start_agent_denied_args`: `--dangerously-skip-permissions`, `--allow-dangerously-skip-permissions`, `--permission-mode bypassPermissions`, `--settings` (entirely), `--allowedTools`/`--allowed-tools`, `--yolo`, `-y`, `--dangerously-bypass-approvals-and-sandbox`; long flags with prefix, `=` and two-element forms, short flags exactly; best effort | A token holder must not start an agent with its checks off or pre-approved; no list can be complete. |
| Allowed despite the risk? | `--agents`, `--mcp-config`, `--plugin-dir` | Owner's call: useful, and not a direct permission bypass. |
| Shell aliases? | A stated limit of the deny list | Herdr types the command into the user's shell, which expands aliases. |
| Malformed deny entries? | `serve` refuses entries containing `=` (naming the space form) and a bare `-` or `--` | They could never match, so the protection would silently be missing. |
| Control characters? | Refused per `char::is_control`, before `pane.split` | Same check as Herdr's; otherwise a stray pane is left behind. |
| `start_agent`'s new pane? | Unlabeled; addressed by its agent's name | The agent name is the name the user agreed. |
| How does `start_agent` know the agent started? | Polls `agent.get` every 250 ms as Herdr's CLI does: ready on `interactive_ready`, failed when `launch_pending` is false and not ready or the name is gone (missing fields count as false; a failed poll call is skipped); 10 s cap; status always reported, `blocked` said as waiting at a prompt | The socket's `agent.start` answers at once; `blocked` counts as ready. |
| `timeout_ms` sent to Herdr? | 60000, longer than Parrot's 10 s wait | A slow or busy start keeps its agreed name; Herdr clears the name at `timeout_ms`. |
| Herdr refuses `agent.start`? | Partial outcome: "I made the pane in tab X, but Y didn't start." | The pane exists; a plain error would invite a retry and a second pane. |
| New server instructions? | Ask before turning an only-tab refusal into a workspace close; start over on a refused code; relay `start_agent`'s reported state | They match the tool contracts. |
| Shell not ready? | `agent.start` not sent; the pane stays and the result says so | Nothing would start in a pane without a prompt. |
| Moving panes between tabs? | Out of scope | `pane.move` is reported to kill the agent in the moved pane. |
| Guarding Parrot's own pane? | Not needed | Parrot runs as a LaunchAgent outside any Herdr session (assumption). |

---

## Open Questions

None. The behaviours T3 and T4 depend on (last-pane close, the only tab,
worktree groups, `agent.start` readiness) come from the Herdr 0.7.5 source
and are confirmed in their manual checks on an isolated session.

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
