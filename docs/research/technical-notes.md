# Herdr Parrot: technical notes

_2026-12-13_

Input for the design docs: what we've learned so far about Herdr's socket API and
how Herdr Parrot could be built. Nothing here is decided yet.

## Herdr model and socket API

Herdr's API is JSON-RPC style: one JSON request per line over a local socket, one
response line back, with no authentication.

- **Model:** workspaces hold tabs, tabs hold panes, and a pane may run an agent.
  Herdr also tracks worktrees, layouts and plugins.
- **Transport:** a Unix domain socket on macOS and Linux, a named pipe on Windows.
  Path comes from `HERDR_SOCKET_PATH`, else `~/.config/herdr/herdr.sock`; named
  sessions get their own socket.
  ([laravel-herdr](https://packagist.org/packages/martin-ro/laravel-herdr))
- **Request shape:** `{"id": ..., "method": "pane.…", "params": {...}}` plus a
  newline; Herdr echoes the `id`.
  ([newt-tui](https://docs.rs/crate/newt-tui/0.8.0/source/src/herdr/protocol.rs))
- **Size:** about 89 to 90 methods; `herdr api schema --json` prints the full
  schema, useful for generating or checking Rust types.
  ([herdr-sdk](https://docs.rs/herdr-sdk))
- **Events:** `events.subscribe` holds a connection open and streams state
  changes; the CLI has no event surface.
  ([herdr-api for Go](https://pkg.go.dev/github.com/cyperx84/herdr-api))
- **Pane methods** cover layout, input, reading terminal content, process info
  and agent state. Pane ids look like `w1:p1`; agents report a status such as
  `blocked`.
  ([Herdr API overview](https://www.greptile.com/grepository/herdrdev/herdr/docs/api-services-and-events))
- **Method names mentioned so far, to confirm against the schema:**
  `workspace.list`, `tab.create`, `pane.read`, `pane.send_text`, `agent.prompt`
  (send a prompt and wait for the agent to finish), `session.snapshot` (the whole
  tree at once), `pane.process_info`. Source: the
  [official socket API page](https://herdr.dev/tui/docs/socket-api/).
- **Protocol versions** change between releases (19 for Herdr 0.8.0, 22 in a
  later client), so check the version on connect. The development machine runs
  Herdr 0.7.5.

## Validated against Herdr 0.7.5 (2026-12-13)

Checked on the development machine with `herdr api schema --json` and read-only
calls (`herdr agent list`, `herdr agent explain`).

- **Protocol 17**, schema version 1. The method list confirms an `agent.*`
  family: `agent.list`, `agent.get`, `agent.read`, `agent.explain`,
  `agent.send_keys`, `agent.prompt`, `agent.wait`, `agent.rename`,
  `agent.focus`, `agent.start`; plus `pane.send_keys`, `pane.send_input`,
  `pane.wait_for_output`, `events.wait`, `events.subscribe`, `session.snapshot`
  and `notification.show`.
- **Agent status** is one of `idle`, `working`, `blocked`, `done`, `unknown`.
  `agent.list` returns, per agent: `pane_id`, `tab_id`, `workspace_id`, `agent`
  (e.g. `claude`), `agent_status`, `cwd`, `terminal_title`, an optional `name`,
  `revision` and `state_change_seq`.
- **How `blocked` is detected:** by per-agent manifests
  (`~/.local/state/herdr/agent-detection/remote/claude.toml`) that match the
  agent's screen or terminal title. For Claude Code there are rules for bash and
  generic permission prompts ("Do you want to proceed?" with numbered options),
  selection forms ("Enter to select · ↑/↓ to navigate · Esc to cancel") and MCP
  elicitation dialogs. `agent.explain` names the rule that fired and its
  evidence.
- **Reading the question:** there is no structured "pending question" object.
  The question is whatever the screen shows; `agent.read` returns it as text
  with ANSI stripped (sources `visible`, `recent`, `recent_unwrapped`,
  `detection`; optional `lines`).
- **Answering:** by keystrokes, `agent.send_keys` (`keys: [..]`) or
  `pane.send_input` (`text` and/or `keys`). The keys that pick an option depend
  on the agent's own UI (for Claude Code, a numbered menu).
- **Seen live:** the Claude Code session in `wF:p1` was reported `blocked` while
  a permission prompt was on screen, and `working` seconds after it was
  answered at the keyboard. State can change between a read and an answer.

### Spike: answering an agent's questions through the API (2026-12-13)

A Claude Code agent was started with `herdr agent start parrot-spike --kind
claude --pane <new pane>` in an empty folder and driven only through Herdr's
API (`agent wait`, `agent explain`, `agent read`, `agent send-keys`,
`pane send-text`). All three kinds of question were answered and the agent
carried on.

| Question | Detection rule | What the screen read showed | Answer sent | Result |
|----------|----------------|-----------------------------|-------------|--------|
| Folder trust on first launch | `live_blocked_form` | Question, folder path, two unnumbered options; cursor on "No, exit" | keys `down`, `enter` | Agent went `idle`, ready |
| Bash permission | `bash_permission_prompt` | "Bash command", the exact command `touch parrot-test.txt`, numbered options 1–3 | key `1` | File created, agent `idle` |
| AskUserQuestion with options | `live_blocked_form` | Question, numbered options with descriptions, "4. Type something else" | key `4`, text `purple`, key `enter` | Agent recorded "→ purple" and replied "Purple" |

Findings that matter for the design:

- **Answering is keystrokes against the agent's own UI.** Numbered menus take
  the option's digit; unnumbered ones need arrow keys; free text needs the
  "type something else" option, then text, then Enter.
- **The default selection can be destructive.** On the trust prompt the cursor
  starts on "No, exit", so a bare Enter would have closed the agent.
- **Status lags behind input.** Right after `agent prompt`, `agent wait --until
  idle` returned at once because the status had not yet left `idle`. Waits must
  target the state expected next, or compare `state_change_seq`.
- **The exact action is on screen** for permission prompts (the command text),
  which US-06 AC-2 needs.
- **`agent read --source recent`** also shows the conversation history,
  including the agent's last reply ("⏺ Purple"), which is input for US-02.
- **Agents can be named.** `agent start <NAME>` and `agent.rename` set a name,
  and every `agent.*` call accepts that name as its target.

## Candidate MCP tools

A first cut of five tools, one Rust MCP server covering phone and laptop.

| Tool | What it does | Likely Herdr method |
|------|--------------|--------------------|
| `list` | Tree of workspaces, tabs and panes, with agent names and status | `session.snapshot` |
| `read_pane` | Recent pane output, ANSI stripped, last N lines | `pane.read` |
| `send` | Type text into a pane and press Enter, or prompt and wait | `pane.send_text`, `agent.prompt` |
| `manage` | Create, rename or close a workspace, tab or pane | `workspace.*`, `tab.*`, `pane.*` |
| `focus` | Bring a workspace, tab or pane to the front | to confirm |

Address agents by spoken names (labels), not raw ids. Later: an event-driven
`wait_for` tool built on `events.subscribe`.

## Transports, security and remote access

Herdr's socket has no auth, so Herdr Parrot is the only gate in front of the
agents.

- **Language:** Rust, single binary, async with Tokio.
- **Laptop:** stdio transport for Claude Code.
- **Phone:** streamable HTTP, added to the Claude app as a custom connector,
  reached through Tailscale Funnel's public HTTPS address.
- **Auth:** at least a long random bearer token; OAuth if custom connectors
  require it.
- **Safety:** allowlist of workspaces Parrot may touch; confirm before closing
  anything.
- **Latency:** aim for tool calls under 1 second so voice replies don't stall.

## Spikes for workspaces by voice, Herdr 0.7.5 (2026-12-23)

Run by the owner in an isolated session (`herdr --session prueba`), never in
the working session. The notes marked "source" come from reading the
[v0.7.5 source](https://github.com/herdrdev/herdr/tree/v0.7.5), with nothing
run. They settle questions from DES-004.

- **`agent.start` arguments are typed into the shell, each one quoted.**
  Command:
  `herdr agent start prueba --kind claude --pane <pane> -- --append-system-prompt 'hola; touch /tmp/parrot-inj $(touch /tmp/parrot-inj2)'`.
  Neither `/tmp/parrot-inj` nor `/tmp/parrot-inj2` was created, and the
  agent, asked about the end of its system prompt, quoted the whole string
  literally. Herdr types the command line into the pane's interactive shell
  with each argument quoted, so spaces, quotes and shell metacharacters are
  harmless. The shell still expands aliases and functions for the command
  name (source: `interactive_unix_shell_command`), and Herdr refuses
  arguments containing control characters.
- **Only the CLI waits for readiness** (source). `herdr agent start --help`
  says success means the agent is ready, but that wait is a loop in the CLI
  (`wait_for_named_agent`). The socket's `agent.start` types the command and
  answers at once with `launch_pending: true`. The CLI's rules: ready when
  `interactive_ready` is true; failed when `launch_pending` is false and the
  agent isn't ready, or when its name is gone. Readiness never comes before a
  3 s settle delay, `blocked` counts as ready, and at `timeout_ms` Herdr
  clears the agent's name.
- **Labels work and persist.** `herdr workspace rename`, `herdr tab rename`
  and `herdr pane rename` all work. Each label shows as a `label` field in
  `workspace list`, `tab list` and `pane list`, and in the sidebar. After a
  detach, `herdr session stop prueba` and `herdr --session prueba`, all three
  labels were still there.
- **Pane ids are numbered per workspace** (for example `wF:p4`), not per tab.
- **Closing the last pane of a tab closes the tab.** If it was the
  workspace's last tab, the workspace closes (source:
  `Workspace::close_pane`). The new empty tab the spike saw came from Herdr
  creating a fresh default workspace because the session had no other
  (`ensure_default_workspace`), not from a replacement tab.
- **A workspace's only tab cannot be closed** (source): `tab.close` answers
  `tab_close_failed`, "cannot close the last tab in a workspace".
- **Worktree groups** (source: `close_selected_workspace`): `workspace.close`
  on a main checkout whose `repo_key` two or more workspaces share closes
  every workspace with that key, linked or not, with no extra confirmation.
  Two main checkouts can be in one group, since any non-linked workspace can
  be the source of a worktree.
- **`agent.start` refusals and reply** (source): it can refuse with
  `agent_pane_busy` (it checks the shell again), `agent_name_taken` or
  `unsupported_agent_kind`; it refuses control characters per
  `char::is_control`; its reply leaves out `launch_pending` and
  `interactive_ready` when false.
- **Unnamed tabs are labelled with their position** (source:
  `tab_display_name`), not their stable `number`: after the second of three
  tabs closes, the survivor has number 3 and label `"2"`.
- **Workspace ids** (source: `generate_workspace_id`) are `w` followed by
  characters from `123456789ABCDEFGHJKMNPQRSTVWXYZ0`.
- **`pane.split` ratio** (source: `split_at`) is the share of the existing
  pane, clamped to 0.1–0.9.

## Folders and processes, Herdr 0.7.5 (2026-12-24)

Measured over the socket on a throwaway `herdr server` with its own home
folder.

- **A workspace reports no folder**, neither in the reply to
  `workspace.create` nor in `herdr workspace get`, even when it was created
  with a `cwd`. Only panes have `cwd` and `foreground_cwd`.
- **Created without `cwd`**, a workspace started in the folder of the focused
  workspace's pane, not in the home folder.
- **`cd` changes both.** After `cd ../out && sleep 100` in a pane, its `cwd`
  and its `foreground_cwd` both showed the new folder.
- **Deleted folder**: `cwd` keeps the old path and `foreground_cwd` is null.
  **Moved folder**: both show the new path.
- **A `cwd` that does not exist is not refused**: `tab.create` answered
  normally and the pane started in the home folder.
- **`pane.process_info`** returns `process_info` with `pane_id`, `shell_pid`,
  `foreground_process_group_id` and `foreground_processes`, each with `pid`,
  `name`, `argv0`, `argv`, `cmdline` and `cwd`. At an idle prompt the only
  foreground process is the shell itself (its `pid` is `shell_pid`); while a
  command runs, the list holds the command instead.

## Prior art

| Project | What it does |
|---------|--------------|
| [herdr-voice-mcp (lorenzkromer)](https://github.com/lorenzkromer/herdr-voice-mcp) | Voice control of Herdr agents from the Claude app; repo returned 404 |
| [herdr-voice-mcp (oliverlukschander)](https://github.com/oliverlukschander/herdr-voice-mcp) | Another copy of the same idea |
| [herdr-mcp (mrvnklm)](https://github.com/mrvnklm/herdr-mcp) | Herdr as a remote connector for Claude voice mode |
| [herdr-voice (brogrammerMW)](https://github.com/brogrammerMW/herdr-voice) | Herdr plugin for real-time voice with Grok, OpenAI or Gemini |
| [Voice Desk](https://github.com/Panbear1983/Voice_Desk) | Phone-call style voice line to coding agents |
| [herdr-sdk](https://docs.rs/herdr-sdk) | Synchronous Rust client for Herdr's socket |

## Open questions

- [ ] Confirm method names and params with `herdr api schema --json`.
- [ ] Does a Claude app custom connector accept a bearer token, or need OAuth?
- [ ] Reuse `herdr-sdk` or write an async client?
- [ ] How much pane output to return so spoken replies stay short?
