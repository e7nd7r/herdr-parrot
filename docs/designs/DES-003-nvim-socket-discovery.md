---
title: "DES-003: Neovim socket discovery — find the RPC socket of the Neovim in a pane"
date: 2026-12-22
status: draft             # draft -> approved -> implemented (then never edited)
iteration: 1              # bumped on each re-approval before implementation
author: Esteban Dorador
tags: [design, herdr-parrot, neovim, process-inspection]
priority: medium
trackId: docs/tracker.md#epic-001-voice-control-for-herdr-agents
prd: PRD-001
serves: [US-09]
feature: EPIC001-F9
cards: []                 # tracked in docs/tracker.md
adrs: [ADR-003]
related_adrs: []
related_designs: [DES-001]
supersedes: []
changelog:
  - 2026-12-22 (v1): Initial draft, split out of DES-001 after review round 1
---

# DES-003: Neovim socket discovery — find the RPC socket of the Neovim in a pane

## Overview

Given a Herdr pane, find the RPC socket of the Neovim running in it, whether
Neovim uses its default socket or a `--listen` path, without any change to
Neovim, the user's editor setup or nvim-mcp. This is a library capability of
Parrot; an editor integration (for example launching nvim-mcp with
`NVIM_LISTEN_ADDRESS` set to the discovered path) builds on it later.

## Goals

1. For a pane running Neovim, return the path of a socket that Neovim itself
   reports in `serverlist()` (US-09 AC-1, AC-2).
2. For a pane with no Neovim, return `None`, not an error (US-09 AC-3).
3. Never block the Tokio runtime, and finish within a total time budget.
4. Keep `unsafe` to one read in one macOS module, enforced by CI.

## Non-Goals

- An MCP tool that uses the socket, and any change to nvim-mcp.
- Windows (Neovim uses named pipes there).
- A name-based fallback (`nvim.<pid>.0` under `$TMPDIR` or
  `$XDG_RUNTIME_DIR`).

---

## Problem Analysis

Verified on macOS with Neovim 0.13.0 and Herdr 0.7.5:

- Herdr's `pane.process_info` returns the pane's `shell_pid` and its
  `foreground_processes` (pid, name, argv).
- Neovim 0.9+ in a terminal runs as a TUI client plus an `--embed` child that
  owns the RPC server. A `--headless` Neovim is one process.
- Without `--listen`, the socket path is unpredictable
  (`$TMPDIR/nvim.$USER/<random>/nvim.<pid>.0` on macOS, usually
  `$XDG_RUNTIME_DIR/nvim.<pid>.0` on Linux). With `--listen <path>` no
  default socket exists.
- Neovim has no way to list other instances' sockets.
- The OS knows which sockets a process holds, but a socket *accepted* from a
  connected client carries the listener's path too. With one client attached,
  `lsof -a -U -p <nvim>` on macOS lists two Unix sockets with the same path;
  on Linux, `/proc/net/unix` shows the same. The listening socket is the one
  in listen state.

---

## Architecture Patterns Analysis

### Look the socket up by name (`nvim.<pid>.0`)
> **DISCARDED**: misses every `--listen` socket and depends on Neovim's
> undocumented directory layout. Not kept as a fallback either. → ADR-003

### Have Neovim or nvim-mcp announce the socket
> **DISCARDED**: makes them aware of Herdr and changes the user's editor
> setup. → ADR-003

### Ask the OS which sockets the process listens on (CHOSEN)
One implementation per OS behind a small trait, chosen at compile time. →
ADR-003

### macOS socket paths through `lsof` instead of `libproc`
> **DISCARDED**: zero `unsafe`, but one subprocess per lookup and parsing of
> `lsof` output. The `unsafe` is one guarded read, fenced by a CI check.

---

## Chosen Approach

```
shell_pid (from pane.process_info)
   │  spawn_blocking ───────────────────────────────────────────────┐
   ▼                                                                │
child_pids (per OS) → descendants → sysinfo: name + cmd, those PIDs │
   ▼                                                                │
candidates: nvim --embed, else nvim with no embed child; shallowest │
   ▼                                                                │
listening_sockets(pid) (per OS): listen state only, deduped        ─┘
   ▼  async, under one total deadline
connect with nvim-rs, call serverlist(), accept if the path is in it
```

Trade-offs accepted: two OS implementations to maintain; one `unsafe` read on
macOS; the crate lint moves from `forbid` to `deny`.

---

## Components

### `nvim` (module)
Discovery only. Takes a PID; knows nothing about MCP. Its caller gets the PID
from Herdr through DES-001's `HerdrClient`.

### Platform probe (`SocketFinder`, one implementation per OS)
Answers two questions about a process: its child PIDs, and the Unix socket
paths it is listening on.

### Validator
Connects to a candidate path with `nvim-rs` and checks it against Neovim's own
`serverlist()`.

---

## Contracts

```rust
/// What the OS can tell about a process. One implementation per OS,
/// chosen at compile time.
pub trait SocketFinder: Send + Sync + 'static {
    /// PIDs whose parent is `pid`.
    fn child_pids(&self, pid: u32) -> Result<Vec<u32>, DiscoveryError>;
    /// Unix socket paths `pid` is listening on: listen state only,
    /// deduplicated, abstract sockets excluded.
    fn listening_sockets(&self, pid: u32) -> Result<Vec<PathBuf>, DiscoveryError>;
}

#[cfg(target_os = "macos")] pub struct MacSocketFinder;   // libproc
#[cfg(target_os = "linux")] pub struct LinuxSocketFinder; // /proc

/// The platform's finder.
pub fn default_finder() -> impl SocketFinder;

/// The RPC socket of the Neovim running under `shell_pid`, if any.
pub async fn find_nvim_socket(
    shell_pid: u32,
    finder: Arc<impl SocketFinder>,
    budget: Duration,              // total, default 800 ms
) -> Result<Option<PathBuf>, DiscoveryError>;

#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
    Os(String),                    // OS query failed for a reason other than permission
    Io(#[from] std::io::Error),
    Panicked,                      // the blocking task panicked (JoinError)
}
```

### Discovery flow

1. **Blocking part, in `tokio::task::spawn_blocking`** (the `JoinHandle` is
   awaited; a `JoinError` becomes `DiscoveryError::Panicked`):
   1. Walk down from `shell_pid` with `child_pids`, collecting descendants
      with their depth.
   2. Refresh only those PIDs with `sysinfo`
      (`ProcessesToUpdate::Some(&pids)`, `ProcessRefreshKind::nothing()` plus
      the command line), never a full process scan.
   3. Candidates: processes named `nvim` whose command line contains
      `--embed`; if none, processes named `nvim` with no `nvim --embed`
      child (a `--headless` Neovim, or Neovim before 0.9).
   4. Order by depth, shallowest first: with several Neovims in one pane
      (Neovim's `:terminal` running another), the outermost wins, which is the
      editor the user started in that pane.
   5. For each candidate, `listening_sockets(pid)`.
2. **Async part, under one deadline** (`tokio::time::timeout(budget, …)`
   around the whole validation, not per attempt): validate candidate paths
   concurrently, in candidate order; connect with `nvim-rs`, call
   `serverlist()`, accept a path only if it appears in the list (compared
   after canonicalizing both). `v:servername` alone is not enough: it returns
   only the first server, so a Neovim with two sockets would fail on the
   second. The first accepted path in candidate order wins.
3. Nothing accepted, or the budget ran out → `Ok(None)`.

### Edge cases

| Case | Result |
|------|--------|
| No Neovim under the pane | `Ok(None)` |
| Several Neovims under one pane | The shallowest candidate |
| Stale socket file (Neovim crashed) | Connect fails, skipped |
| A client (nvim-mcp) connected to Neovim | Accepted sockets are filtered out; one path remains |
| Neovim started with `--listen <path>` | Found: the finder reports `<path>` |
| A plugin in Neovim listens on another Unix socket | Not in `serverlist()`, rejected |
| Process of another user, or permission denied | Skipped |

### Platform finders

- **macOS (`MacSocketFinder`, `src/nvim/macos.rs`)**:
  - `child_pids`: `libproc::processes::listpids(ProcFilter::ByParentProcess { ppid })`.
  - `listening_sockets`: `listpidinfo::<ListFDs>` lists the descriptors; keep
    type `Socket`; read each with `pidfdinfo::<SocketFDInfo>`; keep
    `soi_kind` Unix with `SO_ACCEPTCONN` set in `soi_options` (listen state);
    read the bound path from `soi_proto.pri_un.unsi_addr.ua_sun`; keep
    non-empty paths; dedupe.
  - The union read of the path is the crate's only `unsafe`, guarded by the
    `soi_kind` check, with a `SAFETY` comment, in the one module carrying
    `#[allow(unsafe_code)]`.
- **Linux (`LinuxSocketFinder`, `src/nvim/linux.rs`)**:
  - `child_pids`: `/proc/<pid>/task/<tid>/children` for each thread.
  - `listening_sockets`: read the links in `/proc/<pid>/fd/`, keep
    `socket:[<inode>]`; look the inodes up in `/proc/net/unix`; keep rows in
    listen state (`St` = `01` and `Flags` with `__SO_ACCEPTCON`, `00010000`);
    skip abstract sockets (path starting with `@`); dedupe by path.
  - The `/proc/net/unix` parser is a pure function over the file's text.

### `unsafe` guard

`Cargo.toml` sets `unsafe_code = "deny"` (was `forbid`, which cannot be
overridden per module). CI fails if `allow(unsafe_code)` appears anywhere
except `src/nvim/macos.rs`:

```sh
! grep -rn 'allow(unsafe_code)' src --include='*.rs' | grep -v '^src/nvim/macos.rs:'
```

---

## Dependencies

Verified on crates.io on 2026-12-22. Added to DES-001's list; anything else is
an escalation.

| Crate | Version | For |
|-------|---------|-----|
| `sysinfo` | 0.40.5 | name and command line of the descendant PIDs |
| `libproc` | 0.15.0, under `[target.'cfg(target_os = "macos")'.dependencies]` | macOS children and socket listing |
| `nvim-rs` | 0.10.0, feature `use_tokio` | msgpack-rpc client for `serverlist()`; it enables tokio's `full` feature set |

---

## Usage Examples

```rust
let info: PaneProcessInfo = herdr.call("pane.process_info", json!({"pane": pane})).await?;
let Some(shell_pid) = info.shell_pid else { return Ok(None) };
let socket = nvim::find_nvim_socket(shell_pid, Arc::new(nvim::default_finder()),
                                    Duration::from_millis(800)).await?;
```

---

## File Structure

```
src/nvim/
  mod.rs        # find_nvim_socket, SocketFinder, DiscoveryError, default_finder
  tree.rs       # descendant walk and candidate ordering (pure, over a PID table)
  validate.rs   # serverlist() check under the deadline
  macos.rs      # MacSocketFinder, the one unsafe module
  linux.rs      # LinuxSocketFinder, /proc/net/unix parser
tests/
  nvim_discovery.rs           # #[ignore]: spawns real Neovims
  fixtures/proc_net_unix.txt  # listener, accepted connections, abstract socket
```

---

## Feature

- **Card**: EPIC001-F9 (tracked in `docs/tracker.md`)
- **What it delivers**: `find_nvim_socket` on macOS and Linux.
- **Serves**: PRD-001/US-09
- **Depends on**: EPIC001-F1 (the Herdr client supplies `shell_pid`).
- **Acceptance**:
  - [ ] With Neovim on its default socket, and with `--listen <path>`,
    `find_nvim_socket` returns a path that is in that Neovim's `serverlist()`.
  - [ ] With a client connected to Neovim, the same single path is returned.
  - [ ] With no Neovim under the PID, it returns `None`.
  - [ ] The blocking walk runs in `spawn_blocking`; the call returns within
    its budget even when a candidate socket never answers.
  - [ ] CI on Linux and macOS builds, lints and tests the module; the
    `unsafe` grep passes.

### Tasks

#### T1: Platform finders
- **What it delivers**: `SocketFinder` with `MacSocketFinder` and
  `LinuxSocketFinder`, and the CI `unsafe` guard.
- **Design sections**: Contracts → Platform finders, `unsafe` guard.
- **Acceptance**: unit tests parse the `/proc/net/unix` fixture (listen rows
  kept, accepted and abstract rows dropped, paths deduped); on each OS a test
  binds a listener, connects a client, and gets exactly one path back.

#### T2: Walk, candidates and validation
- **What it delivers**: the descendant walk, candidate ordering,
  `serverlist()` validation under the budget, and `find_nvim_socket`.
- **Design sections**: Contracts → Discovery flow, Edge cases.
- **Acceptance**: unit tests on a synthetic PID table cover embed over plain
  and shallowest first; an `#[ignore]` integration test spawns
  `nvim --headless --listen <tmp>` and a default-socket Neovim with a client
  attached and finds each; a socket that never answers does not exceed the
  budget.

---

## Decisions

| Question | Decided | Why |
|----------|---------|-----|
| How is the socket found? | Ask the OS which Unix sockets the Neovim server process listens on | Works with default and `--listen` sockets; Neovim and nvim-mcp stay unaware of Herdr. → ADR-003 |
| Name-based fallback? | None | Misses `--listen` sockets; validation handles stale files. |
| Which sockets count? | Listen state only, deduped, no abstract sockets | Accepted connections carry the listener's path. |
| How is a candidate validated? | Its path is in `serverlist()`, via `nvim-rs` 0.10.0 | `v:servername` returns only the first server. |
| Time limit? | One total budget (800 ms default) over all validation | Per-attempt limits add up past NFR-02. |
| Blocking work? | `spawn_blocking`, JoinError mapped to an error | The process walk and `/proc` reads block. |
| How narrow is the process refresh? | Only the descendants of `shell_pid` | A full scan costs tens of ms. sysinfo has no children query, so the platform probe adds `child_pids`. |
| `unsafe` on macOS? | One guarded union read in `src/nvim/macos.rs`; lint `deny` plus a CI grep | A separate crate is overkill for one read; `lsof` costs a subprocess per lookup. |
| Several Neovims in one pane? | The shallowest | The editor the user started, not one inside its `:terminal`. |

---

## References

- [libproc 0.15.0](https://docs.rs/libproc/0.15.0)
- [sysinfo 0.40.5](https://docs.rs/sysinfo/0.40.5)
- [nvim-rs 0.10.0](https://docs.rs/nvim-rs/0.10.0)
- [proc(5): /proc/net/unix](https://man7.org/linux/man-pages/man5/proc.5.html)

## Related Documents

- [PRD-001](../prds/PRD-001-voice-control-for-herdr-agents.md)
- [DES-001: Foundation](DES-001-foundation.md)
- [ADR-003: Neovim socket discovery by process](../adr/ADR-003-nvim-socket-discovery-by-process.md)
- [Tracker](../tracker.md)
