---
title: "DES-004: Workspaces by voice — list, create, rename, switch to and close, start and name agents"
date: 2026-12-23
status: draft             # draft -> approved -> implemented (then never edited)
iteration: 1              # bumped on each re-approval before implementation
author: Esteban Dorador
tags: [design, herdr-parrot, mcp, workspaces, confirmation, agents]
priority: high
trackId: docs/tracker.md#epic001-f6-tasks
prd: PRD-001
serves: [US-04, US-03]    # US-04 all criteria; US-03 AC-4 and AC-5 only
feature: EPIC001-F6
cards: []                 # tracked in docs/tracker.md
adrs: [ADR-005, ADR-006]
related_adrs: [ADR-002]
related_designs: [DES-001]
supersedes: []
changelog:
  - 2026-12-23 (v1): Initial draft
---

# DES-004: Workspaces by voice — list, create, rename, switch to and close, start and name agents

## Overview

DES-001 gave Parrot an authenticated MCP endpoint with one diagnostic tool.
This design adds seven tools that let the user organize Herdr by voice:
`list`, `create`, `rename`, `switch_to`, `close`, `start_agent` and
`name_agent`. Things are called by their spoken names, never ids. Closing
anything takes two calls: the first describes exactly what would close and
hands out a short-lived code, and only a second call carrying that code
closes. Agents get agreed names, stored as Herdr agent names.

## Goals

1. Create a workspace, tab or pane with a given name; a workspace in a folder
   the user names, a pane placed by direction and ratio (US-04 AC-1).
2. Rename a workspace, tab or pane, after which the new name resolves
   (US-04 AC-2).
3. Bring a workspace, tab, pane or agent to the front (US-04 AC-3).
4. Close nothing until the user has heard exactly what will close, including
   working agents, and the assistant comes back with a server-issued code
   (US-04 AC-4). → ADR-005
5. Mark agents with no agreed name so the assistant proposes one, and store
   agreed names in Herdr (US-03 AC-4, AC-5). → ADR-006
6. Start a configured agent kind in a new pane, refusing arguments that turn
   off the agent's own permission checks, and answer within the tool deadline.
7. Keep every result short and spoken, with no ids or paths.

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
- A per-tool size cap on results (NFR-03 stays open) and pagination. Lists are
  short by default; pagination is a possible future feature, added only if
  result size becomes a real problem.
- Proving that the user said yes. The confirmation flow forces the assistant
  to ask; it cannot hear the answer.
- Approval of critical actions by push notification (a future idea).
- Prompting agents and reading their replies (EPIC001-F4, EPIC001-F3).
- Guessing or searching for project folders.

---

## Problem Analysis

Facts, checked against Herdr 0.7.5 on protocol 17:

- `session.snapshot` returns the whole tree in one call: workspaces (label,
  number, tab count, pane count, aggregate agent status, active tab), tabs
  (label, number, pane count), panes (label, agent, agent status, cwd),
  agents (name, agent kind, agent status, pane), and the focused ids. Agent
  status is one of `idle`, `working`, `blocked`, `done`, `unknown`.
- Creating: `workspace.create {cwd?, label?, focus?}`,
  `tab.create {workspace_id?, cwd?, label?, focus?}`,
  `pane.split {target_pane_id?, workspace_id?, direction: right|down, ratio?, cwd?, focus?}`.
- Renaming: `workspace.rename {workspace_id, label}`,
  `tab.rename {tab_id, label}`, `pane.rename {pane_id, label}`,
  `agent.rename {target, name}`.
- Focusing: `workspace.focus`, `tab.focus`, `pane.focus`, `agent.focus {target}`.
- Closing: `workspace.close`, `tab.close`, `pane.close`.
- `agent.start {name, kind, pane_id, timeout_ms?, args[]}` needs an existing
  idle shell pane at its prompt, waits until the agent is ready (default
  30 s), and passes `args` to the agent after `--`.
- Herdr has two kinds of name. The **agent name** (`agent.rename`) must match
  `[a-z][a-z0-9_-]{0,31}`, is unique among live agents, is accepted as the
  target of every `agent.*` call, and is cleared when the agent exits, is
  released or is replaced. The **pane label** (`pane.rename`) is free text and
  survives the agent restarting.
- DES-001 limits each Herdr call to 3 s and each tool to 10 s by default.
  Tools that change something send it with `ToolHerdr::command`, and an
  unknown outcome is reported as "I sent it, but I don't have a confirmation
  yet."
- Parrot is stateless JSON over streamable HTTP (ADR-002): it answers each
  request and cannot send the client a request in the middle of a tool call.
- A voice assistant can be told to ask before acting, but nothing in a single
  tool call shows that it did.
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
> **DISCARDED**: one schema for very different inputs; the assistant cannot
> tell from the tool list which fields go with which action, and read-only
> listing would share a tool with closing.

### Tool shape: a few verb tools with a `kind` parameter (CHOSEN)
Seven tools, one per verb. Each verb's inputs are the same across kinds, and
`list` stays read-only.

### Confirmation: a `confirm: true` flag on `close`
> **DISCARDED**: the assistant can send it on the first call, so nothing
> forces it to ask. → ADR-005

### Confirmation: MCP elicitation
> **DISCARDED**: rmcp 3.13 supports it, but Parrot is stateless (ADR-002) and
> cannot make a server-to-client request mid-call, and voice needs a spoken
> yes, not a form. → ADR-005

### Confirmation: server-issued, single-use, short-lived codes (CHOSEN)
The first call returns a preview and a code bound to the target and to what
was shown; only a second call with that code acts, after re-checking the
target. Generic, so later dangerous actions reuse it. → ADR-005

### Agreed names in pane labels
> **DISCARDED**: free text with no uniqueness, and `agent.*` calls cannot
> target a pane label. Pane labels also belong to the user's own pane names
> (US-04 rename). → ADR-006

### Agreed names in both the agent name and the pane label
> **DISCARDED**: two copies that drift (the agent name is cleared on restart,
> the label is not), and renaming an agent would overwrite the user's pane
> name. → ADR-006

### Agreed names as Herdr agent names (CHOSEN)
`agent.rename`; unique, validated, and accepted by every `agent.*` call.
After a restart the name is gone and the assistant proposes again. → ADR-006

### Confirmation codes for naming too
> **DISCARDED** by the owner: naming is reversible and harmless; the server
> instructions carry the rule (DES-001 already ships it).

### Workspace folder: guess or search for project folders
> **DISCARDED**: wrong guesses are silent, and a search walks the disk. The
> user names the folder; Parrot only expands `~` and checks it exists.

### `start_agent`: wait until the agent is ready
> **DISCARDED**: Herdr waits up to 30 s by default, far past the 3 s per-call
> limit and the 10 s tool deadline. Parrot returns quickly and the assistant
> checks back with `list`.

### `start_agent`: typed fields per provider (`model`, `effort`, …)
> **DISCARDED**: a schema per CLI that goes stale with each release. Arguments
> pass through as given, with a configurable deny-list for flags that disable
> the agent's own permission checks.

---

## Chosen Approach

```
tool call (spoken names)
   │
   ▼
session.snapshot ──► resolve target(s) ──► not found / ambiguous: closest candidates, nothing done
   │
   ├─ list, switch_to, rename, create, name_agent: one command, spoken result
   │
   ├─ close, no code:   describe what would close ─► Confirmations::issue ─► preview + code
   ├─ close, with code: Confirmations::redeem ─► snapshot again ─► same target, same fingerprint?
   │                       yes ─► close command      no ─► refuse, nothing closed, start over
   │
   └─ start_agent: checks (kind, name, args) ─► pane.split ─► wait for shell ─► agent.start (short)
                     ready ─► "started"      not ready yet ─► "started, but it isn't ready yet"
```

Every tool takes one snapshot first and resolves spoken names against it, so
results reflect one moment. Pending confirmations live in memory in the
running `serve` process and are lost on restart, which only means starting
the close over.

Trade-offs accepted: a close takes two round trips through the assistant; a
target can change in the moment between the re-check and the close command;
agreed names do not survive an agent restart.

---

## Components

### `mcp` (changed)
Registers the seven tools on `Parrot`, each running through
`ToolRunner::run`, and appends F6's rules to the server instructions. Holds an
`Arc<Confirmations>` created once by `serve`, shared by every request (the
stateless transport builds a handler per request, so the map cannot live in
the handler itself), and the two `start_agent` settings.

### `workspace` (new, under `mcp`)
The seven tool bodies, one file each. Knows Herdr's method names and the
spoken wording of results.

### `snapshot` (new, under `herdr`)
Typed `session.snapshot` result. Unknown fields are ignored, so a newer Herdr
that adds fields does not break it.

### `resolve` (new, under `mcp`)
Pure functions over a `Snapshot`: match a spoken name to a workspace, tab,
pane or agent, or return the closest candidates. Knows nothing about MCP.

### `confirm` (new, top level)
Generic two-step confirmation: issue a code bound to an action, a target and
a fingerprint; redeem it once. Knows nothing about Herdr or closing, so later
dangerous actions reuse it. → ADR-005

### `names` (new, top level)
Normalizes a spoken agent name to Herdr's rule and says why one is invalid.

### `config` (changed)
Two settings: `start_agent_kinds` and `start_agent_denied_args`.

### `speech` (changed)
New fixed sentences for refusals and outcomes (Contracts → Spoken results).

---

## Contracts

### Tools

Inputs are JSON objects with schemas from `schemars`: strings, except `ratio`
(a number) and `args` (a list of strings). Names and targets are spoken names. No tool returns an id or a path.

| Tool | Inputs | Changes Herdr | Returns |
|------|--------|---------------|---------|
| `list` | `workspace?` | no | Without `workspace`: one line per workspace with its name and agent counts. With it: that workspace's tabs, panes, agents and agreed names, unnamed agents marked |
| `create` | `kind` (`workspace`\|`tab`\|`pane`), `name`, `path?`, `in?`, `workspace?`, `direction?` (`right`\|`down`), `ratio?` | yes | "Created tab tests in pergamini." |
| `rename` | `kind` (`workspace`\|`tab`\|`pane`), `target`, `new_name`, `workspace?` | yes | "Renamed tab tests to checks." |
| `switch_to` | `kind` (`workspace`\|`tab`\|`pane`\|`agent`), `target`, `workspace?` | yes | "Pergamini is in front." |
| `close` | `kind` (`workspace`\|`tab`\|`pane`), `target`, `workspace?`, `confirmation?` | only with a valid code | First call: preview plus code. Second call: "Closed tab tests." |
| `start_agent` | `agent_kind`, `name`, `in`, `workspace?`, `path?`, `direction?`, `ratio?`, `args?` (list) | yes | "Started backend in pergamini." or "I started backend, but it isn't ready yet." |
| `name_agent` | `agent`, `name`, `workspace?` | yes | "Named it front-end." |

`list` is annotated `read_only_hint = true`; `close` is annotated
`destructive_hint = true`.

### Target resolution

Shared by every tool. Input: `kind`, the spoken `target`, an optional
`workspace` scope, and the snapshot.

1. **Normalize** both sides: trim, lowercase, collapse runs of whitespace to
   one space. For agent names, also turn spaces into hyphens (as in `names`).
2. **Candidates by kind**:
   - workspace: workspace labels; a target that is only digits also matches
     the workspace number;
   - tab: tab labels, and tab numbers for an all-digit target, within the
     `workspace` scope if given, else across all workspaces;
   - pane: pane labels, and the agreed name of the agent running in the pane,
     within the scope;
   - agent: agreed agent names, and the label of the agent's pane, within the
     scope;
   - `in` (for `create` pane and `start_agent`): tabs and panes, as above.
3. **Exact match** after normalization: one → resolved. Several (for example
   two workspaces each with a tab "tests") → ambiguous.
4. **No exact match** → not found, with up to three closest candidates of
   that kind: first names that start with the target, then names that contain
   it, then names within edit distance 2; ties in snapshot order.
5. **Answer** when not resolved, with nothing done:
   - not found: "I couldn't find a tab called tets. The closest are tests and
     test db." With no close candidates: "There's no tab called tets in
     pergamini. Its tabs are notes and tests." (up to five names);
   - ambiguous: "There are two tabs called tests: in pergamini and in parrot.
     Which one?"
   Candidates are spoken with the workspace (and tab, for panes) that tells
   them apart. Unnamed panes are spoken as "the claude pane" or "an unnamed
   shell pane", never by id.

### `list`

Without `workspace`, one line per workspace, in workspace order:

> 3 workspaces. Pergamini: 2 agents working, 1 idle. Parrot: 1 idle. Notes:
> no agents.

Counts are `working` and `idle`; `blocked`, `done` and `unknown` are named
only when present, with Herdr's word ("1 blocked").

With `workspace`, that workspace only:

> Pergamini, 2 tabs. Tab 1, editor: pane api with claude agent backend,
> working; pane shell, no agent. Tab 2, tests: pane runner with a claude agent
> with no agreed name, idle.

An agent whose Herdr name is empty is spoken as "with no agreed name", which
is the marker the server instructions tell the assistant to act on (US-03
AC-4). Folders are never spoken.

### `create`

- **workspace**: `path` is required, passed as the user said it. Parrot
  expands a leading `~` to the home folder; the result must be an existing
  directory. Otherwise nothing is created: "I need the folder for the new
  workspace." or "There's no folder called pergamini under repos." (spoken by
  its last two components, never in full). Calls
  `workspace.create {cwd, label: name, focus: false}`.
- **tab**: in the `workspace` scope (or the focused workspace when none is
  given), `tab.create {workspace_id, cwd?, label: name, focus: false}`.
- **pane**: `in` names a pane, or a tab (whose last pane in snapshot order is
  split). `pane.split {target_pane_id, direction, ratio?, cwd?, focus: false}`,
  then `pane.rename {pane_id, label: name}` if `pane.split` takes no label.
  `direction` defaults to `right`. `ratio`, if given, must be strictly between
  0 and 1, else nothing is created.
- Tabs and panes inherit the workspace's folder; `path` overrides it for that
  one tab or pane, with the same `~` expansion and existence check. How the
  workspace's folder is found is an Open Question.
- Names: trimmed, must not be empty. Labels are free text otherwise.

### `rename`

Resolves `target`, then `workspace.rename`, `tab.rename` or `pane.rename`
with `new_name` as the label. A new name that would make two siblings share a
label (two tabs in one workspace, two workspaces) is refused: "There's
already a tab called checks in pergamini." Agents are renamed with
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
    pub target: T,              // the resolved target, with Herdr ids (never spoken)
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

- A **code** is 8 lowercase letters and digits from `getrandom`. It is bound
  to one action and one target; it is not a secret beyond that, because anyone
  who can call `close` can get a code.
- Expired entries are dropped on every `issue` and `redeem`. At most 32 codes
  are pending; issuing one more drops the oldest.
- The generic type parameter lets each action store its own target type; the
  implementation may erase it (for example `Box<dyn Any + Send>`).

### `close`

**First call** (no `confirmation`): resolve the target, describe everything
that would close, and issue a code. Nothing is closed.

- workspace: all its tabs, panes and agents;
- tab: all its panes and agents;
- pane: the pane and its agent.

The fingerprint holds one entry per pane that would close, with the target's
kind and Herdr id, and each agent's name, kind and status:
`"<pane id>|<agent kind or ->|<agent name or ->|<status or ->"`.

> Closing tab tests in pergamini closes 2 panes and 2 agents: backend, still
> working, and a claude agent with no agreed name, idle. Ask the user to
> confirm. Confirmation code: k7m2p9qa. Never read the code aloud.

Every agent is named with its status, and a working one is said as "still
working". If closing the last pane also closes its tab, the preview says so
(Open Question).

**Second call** (with `confirmation`), in order:

1. `redeem` the code for action `close`. Unknown or reused: "That
   confirmation isn't valid or was already used, so nothing was closed. Ask me
   again to hear what would close." Expired: "That confirmation expired, so
   nothing was closed. …"
2. The call's `kind` and resolved `target` must be the code's. Otherwise:
   "That confirmation was for something else, so nothing was closed." The code
   is spent either way.
3. Take a new snapshot, find the target by its Herdr id, and rebuild the
   fingerprint. Gone: "It's already closed." Different (a pane or agent added
   or removed, or an agent changed between working and idle): "That changed
   since I described it, so I closed nothing. Ask again to hear what would
   close now."
4. `workspace.close`, `tab.close` or `pane.close` with `command`: "Closed tab
   tests in pergamini."

Every close, of any kind, goes through these two steps.

### Agent names

```rust
/// Herdr's rule for agent names.
pub const AGENT_NAME: &str = "[a-z][a-z0-9_-]{0,31}";

/// "Front End" -> "front-end". Lowercase, trim, runs of whitespace to one hyphen.
pub fn normalize(spoken: &str) -> String;

pub enum NameError {
    Empty,
    BadStart,       // does not start with a letter
    BadCharacter,   // other than a-z, 0-9, _ and -
    TooLong,        // over 32 characters
}
```

Each `NameError` has a spoken reason, for example: "Names must start with a
letter and use only letters, numbers and hyphens, up to 32 characters."

### `name_agent`

1. Resolve `agent` (Target resolution, kind agent).
2. Normalize `name`; refuse an invalid one with its reason.
3. Refuse a name another live agent already has: "Another agent is already
   called front-end." A `Remote` refusal from `agent.rename` that Herdr gives
   for the same reason is spoken the same way.
4. `agent.rename {target, name}` with `command`: "Named it front-end."

No confirmation code: the server instructions require the assistant to ask
first (ADR-006).

### `start_agent`

Checks, before anything is sent, each refused with a spoken reason and
nothing created:

1. `agent_kind` is in `start_agent_kinds`: "I can only start claude agents."
2. `name` normalizes to a valid agent name, free among live agents.
3. Every argument passes the denied-argument rule and the argument character
   rule (both below).
4. `path`, if given, is an existing directory (as in `create`).
5. `in` resolves to a tab or a pane (as in `create` pane).

Then, within the default 10 s tool deadline:

1. `pane.split` next to the resolved pane (or the tab's last pane), with
   `direction` (default `right`), `ratio?`, `cwd?` and `focus: false`.
2. Wait for the new pane's shell: poll `pane.process_info` every 100 ms, up to
   1.5 s, until it reports a shell PID and no other foreground process.
3. `agent.start {name, kind, pane_id, timeout_ms: 2000, args}` with
   `command`. The 2 s Herdr timeout stays under the 3 s per-call limit.
4. Answers:
   - ready: "Started backend in pergamini.";
   - Herdr reports the agent is not ready within `timeout_ms`, or the shell
     was not ready in step 2 and `agent.start` was still sent: "I started
     backend, but it isn't ready yet." (not marked as an error);
   - transport timeout or unreadable reply after sending: DES-001's "I sent
     it, but I don't have a confirmation yet.";
   - `agent.start` refused after the pane was created: "I made the pane, but
     couldn't start the agent." The pane stays: removing it would be a close,
     which needs the user's confirmation.

The assistant checks back with `list`.

**Denied-argument rule.** Each entry of `start_agent_denied_args` is either a
flag (`--yolo`) or a flag and value separated by one space
(`--permission-mode bypassPermissions`). For matching only, each argument is
also split on whitespace, so a flag and value given as one element are caught.
Matching is exact and case-sensitive. An argument list is refused when, for
some entry:

- flag-only entry `F`: an argument equals `F`, or starts with `F=`;
- flag-and-value entry `F V`: an argument equals `F=V`, or an argument equals
  `F` and the next one equals `V`.

Refusal: "I won't pass --yolo: it turns off the agent's own permission
checks." Abbreviated long options are an Open Question.

**Argument character rule** (safe default until the shell-injection spike
settles it, Open Questions): every argument must match
`[A-Za-z0-9._,:/=@+-]+`. Anything else (spaces inside an argument, quotes,
`;`, `|`, `&`, `$`, backticks, parentheses, redirections, globs, `~`,
newlines) is refused: "I can't pass that argument: it has characters I don't
allow yet."

### Settings (added to DES-001's `Settings`)

```toml
# Agent kinds start_agent may launch, as Herdr names them.
start_agent_kinds = ["claude"]

# Arguments start_agent refuses: flags that turn off an agent's own permission
# checks. An entry is a flag, or a flag and its value separated by one space;
# "--flag=value" and the flag followed by its value are both refused.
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
empty, or a denied entry has more than one space or does not start with `-`.
An empty `start_agent_kinds` is allowed and refuses every start.

### Spoken results

Added to `speech`, all plain sentences, not marked `isError` unless noted:

| Case | Sentence |
|------|----------|
| not found, ambiguous | as in Target resolution (`isError`) |
| missing or bad folder | "I need the folder for the new workspace." / "There's no folder called {last two components}." (`isError`) |
| bad ratio | "The ratio must be between 0 and 1, like 0.5." (`isError`) |
| close preview | as in `close`, first call |
| confirmation refused | as in `close`, second call (`isError`) |
| invalid or taken agent name | as in Agent names, `name_agent` (`isError`) |
| kind not allowed, denied or disallowed argument | as in `start_agent` (`isError`) |
| started, not ready yet | "I started {name}, but it isn't ready yet." |

### Server instructions (appended to DES-001's)

Appended after DES-001's text, which already carries the naming rule:

> Workspaces, tabs and panes are called by their names in Herdr. Call list
> first for one line per workspace, and ask for one workspace's details only
> when you need them. When a tool answers with the closest names, ask the user
> which one they meant.
> Closing anything takes two steps. The first close call closes nothing: read
> its description aloud, including every agent still working, and ask the
> user to confirm. Only after a clear yes, call close again with the
> confirmation code it gave you. If the user says no, or does not answer, do
> nothing. Never read a code aloud, never reuse one, and never send a code the
> user did not confirm; if a code is refused, start over with a new first call.
> When list shows an agent with no agreed name, or before starting an agent,
> propose a name and ask; call name_agent or start_agent only after the user
> agrees or gives another. An agent that restarts loses its name: propose one
> again, perhaps its pane's name.

---

## Dependencies

None added. Codes use `getrandom` 0.4.4 (already a dependency); schemas use
`schemars` 1.2.3; the edit distance for candidates is a small function in
`resolve`.

---

## Usage Examples

A close, as the assistant sees it:

```
→ close {kind: "tab", target: "tests", workspace: "pergamini"}
← Closing tab tests in pergamini closes 2 panes and 2 agents: backend, still
  working, and a claude agent with no agreed name, idle. Ask the user to
  confirm. Confirmation code: k7m2p9qa. Never read the code aloud.
   (assistant reads the preview aloud; user: "yes")
→ close {kind: "tab", target: "tests", workspace: "pergamini", confirmation: "k7m2p9qa"}
← Closed tab tests in pergamini.
```

Starting an agent:

```
→ start_agent {agent_kind: "claude", name: "Front End", in: "editor",
               workspace: "pergamini", direction: "down", ratio: 0.3,
               args: ["--model", "opus"]}
← I started front-end, but it isn't ready yet.
```

---

## File Structure

```
src/
  confirm.rs            # Confirmations, Fingerprint, ConfirmError (generic)
  names.rs              # normalize, NameError
  config.rs             # + start_agent_kinds, start_agent_denied_args
  speech.rs             # + new sentences
  herdr/
    snapshot.rs         # Snapshot, Workspace, Tab, Pane, Agent
  mcp/
    mod.rs              # seven tools registered, instructions appended
    resolve.rs          # target resolution and candidates (pure)
    workspace/
      list.rs
      create.rs
      rename.rs
      switch_to.rs
      close.rs
      start_agent.rs    # + denied-argument and character rules (pure)
      name_agent.rs
tests/
  workspace_tools.rs    # every tool against a stub Herdr
  fixtures/snapshot.json  # recorded from Herdr 0.7.5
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
    close, including working agents. Only the second call with a valid code
    closes. A missing, wrong, expired or reused code, or a changed target,
    closes nothing. (US-04 AC-4)
  - [ ] `list` marks unnamed agents. `name_agent` sets the Herdr agent name,
    normalized. The server instructions carry the naming and closing rules.
    (US-03 AC-4, AC-5)
  - [ ] `start_agent` starts only configured kinds, refuses denied args with a
    reason, creates the pane first, then starts the agent, and returns
    quickly.
  - [ ] `list` gives one line per workspace by default, details only for a
    named workspace, and no ids anywhere.

### Tasks

#### T1: Target resolution and `list`
- **What it delivers**: the typed snapshot, target resolution with closest
  candidates, and the `list` tool.
- **Design sections**: Components → `snapshot`, `resolve`; Contracts → Target
  resolution, `list`.
- **Acceptance**: unit tests over the recorded snapshot cover exact and
  case-insensitive matches, tab and workspace numbers, panes by agent name,
  scope by workspace, ambiguous names, and up to three candidates when nothing
  matches; `list` without a workspace gives one line per workspace with
  counts, with one gives its tabs, panes and agents, marks agents with no
  agreed name, and no result contains an id or a path.

#### T2: `create`, `rename` and `switch_to`
- **What it delivers**: the three tools.
- **Design sections**: Contracts → `create`, `rename`, `switch_to`.
- **Acceptance**: against a stub Herdr, each kind sends the expected method
  and parameters through `command`; a workspace with a missing, nonexistent or
  non-directory path creates nothing and says why; `~` is
  expanded; a pane gets direction and ratio, and a ratio outside (0, 1) is
  refused; a duplicate sibling name is refused; manual check on live Herdr:
  each item appears, is renamed and comes to the front.

#### T3: Generic confirmation codes and `close`
- **What it delivers**: `confirm` and the `close` tool.
- **Design sections**: Components → `confirm`; Contracts → Confirmation codes,
  `close`.
- **Acceptance**: unit tests on `Confirmations`: a code works once, expires
  after its TTL, is refused for another action, and the 33rd pending code
  drops the oldest; against a stub Herdr: the first call sends no close
  method and names every agent with its status; the second call closes only
  with a valid code for the same kind and target; a missing, wrong, expired,
  reused or mismatched code, or a changed pane or agent set or status, sends
  no close method; manual check on live Herdr: closing a tab with a working
  agent is previewed, then closed after the second call.

#### T4: `start_agent`, `name_agent`, settings and server instructions
- **What it delivers**: the two tools, `names`, the two settings, and the
  appended server instructions.
- **Design sections**: Components → `names`, `config`; Contracts → Agent
  names, `name_agent`, `start_agent`, Settings, Server instructions.
- **Acceptance**: the shell-injection spike (Open Questions) is done first
  and its result recorded; unit tests on `normalize` ("Front End" →
  `front-end`) and each `NameError`; the denied-argument rule refuses each
  default entry in its plain, `=` and two-argument forms and in a single
  element with a space, and accepts `--model opus`; against a stub Herdr: an
  unconfigured kind or denied argument creates nothing; `pane.split` comes
  before `agent.start`; an agent that is not ready in time gives "isn't ready
  yet" well inside the deadline; a taken name is refused; `name_agent` sends
  `agent.rename` with the normalized name; the handler's `initialize`
  response carries the appended instructions; manual check on live Herdr: a
  claude agent starts in a new pane with its name, and `list` shows it.

---

## Decisions

| Question | Decided | Why |
|----------|---------|-----|
| Design altitude? | Full document | Seven tools, a reusable confirmation mechanism and a security setting. |
| Which stories? | US-04 (all criteria) and US-03 AC-4, AC-5 | Agreed names belong with organizing; F4 keeps prompting (US-03 AC-1–AC-3, AC-6). |
| Result size cap (NFR-03)? | None in this design; NFR-03 stays open | Lists are short by default; pagination is a possible future feature if size becomes a real problem. |
| Tool shape? | Seven verb tools with a `kind` parameter | Fewer tools than one per action and kind; clearer schemas than one `manage` tool. |
| How are things targeted? | Spoken names, case-insensitive, never ids; closest candidates when nothing or several match | Voice has no ids; the assistant asks instead of guessing. |
| Where does a new workspace live? | An explicit `path` the user says; `~` expanded; must exist | No guessing or searching for project folders. |
| Folder of new tabs and panes? | The workspace's folder, unless `path` overrides it | The usual case needs no folder spoken. |
| How is a new pane placed? | Split `right` or `down` next to a given pane, optional initial `ratio` | Matches `pane.split`; later layout changes are F10. |
| How is closing confirmed? | Server-issued, single-use code from a first call that closes nothing; re-checked on use | A flag can be sent on the first call; elicitation is impossible on a stateless server and voice needs a spoken yes. → ADR-005 |
| How long does a code live? | About 1–2 minutes (2 minutes) | Long enough to read a preview aloud and hear an answer. |
| Which closes need it? | Every close, of any kind | "Confirmation applies before closing any agent." |
| What if the target changed? | Refuse and start over | The user agreed to what they heard, not to the new state. |
| Does it prove the user said yes? | No; it forces the assistant to ask | The server cannot hear the user. Push approval is a future idea. |
| Where are agreed names stored? | Herdr agent names via `agent.rename`; pane labels stay the panes' own names | Unique, validated and accepted by every `agent.*` call. → ADR-006 |
| After an agent restarts? | Its name is gone; the assistant proposes again, perhaps the pane's label | Herdr clears agent names on exit. → ADR-006 |
| Is naming confirmed by code? | No; server instructions only | Naming is reversible; DES-001 already ships the rule. |
| Spoken names that break Herdr's rule? | Normalized (lowercase, spaces to hyphens); still invalid or taken → spoken reason | "Front End" should just work. |
| Which agents can be started? | Kinds in `start_agent_kinds`, default `["claude"]` | Plain config, no ADR. |
| Extra arguments? | Passed through as given; no per-provider fields | The assistant formats them per CLI; typed fields go stale. |
| Permission-bypass flags? | Refused by `start_agent_denied_args`, with a spoken reason | A token holder must not start an agent with its own checks off. |
| Does `start_agent` wait for the agent? | No: pane first, short `agent.start`, "isn't ready yet" if needed | Herdr's 30 s wait exceeds the 3 s call limit and 10 s tool deadline. |
| Moving panes between tabs? | Out of scope | `pane.move` is reported to kill the agent in the moved pane. |
| Layout control? | New US-10 and EPIC001-F10, designed later as DES-005 | Keeps F6 one feature. |
| Guarding Parrot's own pane? | Not needed | Parrot runs as a LaunchAgent outside any Herdr session (assumption). |
| Shell metacharacters in arguments? | Refused until the spike settles it | `agent.start` may type the command into a shell. |

---

## Open Questions

- **Shell injection (blocks T4).** Does Herdr's `agent.start` pass `args`
  through a shell? It needs an idle shell pane at its prompt, so it may type
  the command line. If it does, an argument with shell metacharacters could
  run commands. A spike in an isolated `herdr --session <name>` must check
  this, for example with an argument containing `;`, `$(…)` and quotes,
  before T4 is built. Until then the argument character rule refuses anything
  outside `[A-Za-z0-9._,:/=@+-]`.
- **Last pane.** Does closing the last pane of a tab also close the tab (and
  the last tab its workspace)? If so, the preview must say so.
- **Workspace folder.** The snapshot has no workspace folder. Proposed: omit
  `cwd` on `tab.create` and `pane.split` and let Herdr use the workspace's
  folder; if Herdr does not, use the folder of the workspace's first pane.
  To check on live Herdr in T2.
- **Abbreviated flags.** Some CLIs accept an unambiguous prefix of a long
  option (`--dangerously-skip`). Should the deny rule also refuse prefixes of
  denied flags?
- **Shell readiness.** The 100 ms poll of `pane.process_info` for up to 1.5 s,
  and Herdr's error when `agent.start` finds no idle shell, are to confirm on
  live Herdr in T4.

Details picked in this design, for the owner to confirm:

- An optional `workspace` input on `create`, `rename`, `switch_to`, `close`,
  `start_agent` and `name_agent` scopes the lookup; without it, every
  workspace is searched (and `create` tab uses the focused workspace).
- Workspace and tab numbers match only an all-digit target.
- A pane also resolves by the agreed name of its agent, and an agent by its
  pane's label, so "close backend" and "name the agent in runner" work.
- `close` kinds are workspace, tab and pane; an agent is closed by closing its
  pane.
- `in` naming a tab splits the tab's last pane.
- Closest candidates: up to three, prefix then substring then edit distance
  2; up to five names listed when none are close.
- New items are created with `focus: false`; `switch_to` brings them forward.
- A rename that duplicates a sibling's label is refused.
- `list` counts `working` and `idle`, and names `blocked`, `done` and
  `unknown` only when present.
- Codes: 8 lowercase letters and digits, 2-minute TTL, at most 32 pending
  (oldest dropped); the code goes in the result text with "Never read the
  code aloud."
- `agent.start` gets `timeout_ms: 2000`; a pane whose agent fails to start is
  left in place.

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
- [Research: technical notes](../research/technical-notes.md)
- [Tracker](../tracker.md)
