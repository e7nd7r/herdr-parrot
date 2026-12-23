---
title: "DES-003: Neovim socket discovery — find the RPC socket of the Neovim in a pane"
date: 2026-12-22
status: approved          # draft -> approved -> implemented (then never edited)
iteration: 2              # bumped on each re-approval before implementation
author: Esteban Dorador
tags: [design, herdr-parrot, neovim, process-inspection]
priority: medium
trackId: docs/tracker.md#epic001-f9-tasks
prd: PRD-001
serves: [US-09]
feature: EPIC001-F9
cards: []                 # tracked in docs/tracker.md
adrs: [ADR-003]
related_adrs: []
related_designs: [DES-001]
supersedes: []
changelog:
  - 2026-12-22 (v1): Initial draft, split out of DES-001 after review round 1; revised in review round 2; macOS CI deferred (wrapper crate checked locally on macOS)
  - 2026-12-23 (v1): Repository toolchain raised from Rust 1.91.1 to 1.95.0, because sysinfo 0.40.5 requires 1.95; the sysinfo pin is unchanged
  - 2026-12-23 (v2): Relative `--listen` paths corrected against Neovim 0.13.0: Neovim expands `serverlist()` itself, because it returns relative entries verbatim and Parrot runs in another directory; relative `--listen` followed by `:cd` is a known limitation; the relative example is `./foo.sock`, because a bare `foo.sock` is a server name, not a path
  - 2026-12-23 (v2): Two failure cases settled in PR review: relative paths are dropped when the process's working directory is unknown, because they could match another Neovim's socket in Parrot's own directory; a candidate whose socket query fails is skipped, because another may still have the socket
  - 2026-12-23 (v2): Linux reads `/proc/<pid>/net/unix` instead of `/proc/net/unix`, which lists only the sockets of Parrot's own network namespace and misses a Neovim started in another one (for example under `unshare -n`)
  - 2026-12-23 (v2): Neovim is recognized by the base name of `argv[0]` or of the executable with symlinks resolved, not by the process name, which differs for a `vim` symlink or a wrapper that keeps `argv[0]`; a renamed binary is a known limitation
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
3. Never block the Tokio runtime, and return to the caller within one
   end-to-end time budget.
4. Keep the main crate free of `unsafe`: `forbid(unsafe_code)` stays, and the
   few `unsafe` macOS calls live in a small wrapper crate.

## Non-Goals

- An MCP tool that uses the socket, and any change to nvim-mcp.
- Windows and other non-macOS, non-Linux targets (they build, and discovery
  reports "not supported").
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
- The path the OS reports is the string passed to `bind`: `nvim --listen
  ./foo.sock` shows up as the relative `./foo.sock`, and `serverlist()`
  returns it verbatim too. A bare `--listen foo.sock` is not a path: Neovim
  takes it as a server name and binds the absolute
  `<runtime dir>/foo.sock.<pid>.0`.
- `:cd` changes the Neovim process's working directory, while a relative
  socket stays where it was bound. Nothing reports the original directory.
- `sysinfo` has no children query. Linux's `/proc/<pid>/task/<tid>/children`
  needs `CONFIG_PROC_CHILDREN`, which some minimal and container kernels lack.
- libproc 0.15.0's `pidcwd` returns "not implemented for macos"; the
  process's working directory comes from `proc_pidinfo` with
  `PROC_PIDVNODEPATHINFO` (in the `libc` crate).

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
> `lsof` output.

### `unsafe` in the main crate, lint `deny` plus a CI grep
> **DISCARDED**: a grep misses `#[expect(unsafe_code)]` and attributes split
> across lines, and `deny` can be overridden anywhere. A wrapper crate keeps
> `forbid` in the main crate, which nothing can override.

---

## Chosen Approach

```
shell_pid (from pane.process_info)
   │  ┌─ tokio::time::timeout(budget, …) end to end ───────────────────────┐
   ▼  │                                                                    │
spawn_blocking:                                                            │
  child_pids (per OS, fallback to ppid scan on Linux) → descendants        │
  sysinfo: cmd + exe, those PIDs only                                      │
  candidates: nvim --embed, else nvim with no embed child; shallowest first│
  listening_sockets(pid) (per OS): listen state, absolute, deduped         │
   ▼                                                                       │
async: connect with nvim-rs, accept if the path is in serverlist()         │
   └───────────────────────────────────────────────────────────────────────┘
on timeout: the best candidate accepted so far, else None
```

Workspace layout: the main crate `herdr-parrot` (with `forbid(unsafe_code)`)
and a macOS-only wrapper crate `herdr-parrot-macos` that turns libproc and
`libc` calls into safe functions.

Trade-offs accepted: two OS implementations to maintain; a second crate in
the repository; on timeout the blocking thread finishes in the background.

---

## Components

### `nvim` (module, main crate)
Discovery only. Takes a PID; knows nothing about MCP. Its caller gets the PID
from Herdr through DES-001's `HerdrClient`.

### Platform probe (`SocketFinder`, main crate, one implementation per OS)
Answers questions about a process: its child PIDs, and the absolute Unix
socket paths it is listening on. The macOS implementation calls
`herdr-parrot-macos`; the Linux one reads `/proc`; any other target gets a
finder that reports "not supported".

### `herdr-parrot-macos` (workspace crate, macOS only)
The only place with `unsafe`. Exposes three safe functions and knows nothing
about `SocketFinder` or Neovim:

```rust
pub fn child_pids(pid: u32) -> io::Result<Vec<u32>>;
pub fn listening_unix_sockets(pid: u32) -> io::Result<Vec<PathBuf>>; // as bound, may be relative
pub fn cwd(pid: u32) -> io::Result<PathBuf>;
```

The whole crate is `#![cfg(target_os = "macos")]`, sets
`#![deny(unsafe_op_in_unsafe_fn)]`, and every `unsafe` block carries a
`SAFETY` comment.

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
    /// Unix socket paths `pid` is listening on: listen state only, relative
    /// paths resolved against the process's working directory, deduplicated,
    /// abstract sockets excluded.
    fn listening_sockets(&self, pid: u32) -> Result<Vec<PathBuf>, DiscoveryError>;
}

#[cfg(target_os = "macos")] pub struct MacSocketFinder;   // calls herdr-parrot-macos
#[cfg(target_os = "linux")] pub struct LinuxSocketFinder; // /proc
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub struct UnsupportedFinder;                             // every call: DiscoveryError::Unsupported

/// The platform's finder.
pub fn default_finder() -> impl SocketFinder;

/// The RPC socket of the Neovim running under `shell_pid`, if any.
pub async fn find_nvim_socket(
    shell_pid: u32,
    finder: Arc<impl SocketFinder>,
    budget: Duration,              // end to end, default 800 ms
) -> Result<Option<PathBuf>, DiscoveryError>;

#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
    Os(String),                    // OS query failed for a reason other than permission
    Io(#[from] std::io::Error),
    Panicked,                      // the blocking task panicked (JoinError)
    Unsupported,                   // no finder for this operating system
}
```

### Discovery flow

The whole flow runs inside one `tokio::time::timeout(budget, …)`, so the
caller gets an answer within the budget even if the blocking part is slow
(the blocking thread is not cancelled; it finishes in the background and its
result is dropped).

1. **Blocking part, in `tokio::task::spawn_blocking`** (the `JoinHandle` is
   awaited; a `JoinError` becomes `DiscoveryError::Panicked`):
   1. Walk down from `shell_pid` with `child_pids`, collecting descendants
      with their depth.
   2. Refresh only those PIDs with `sysinfo`
      (`ProcessesToUpdate::Some(&pids)`, `ProcessRefreshKind::nothing()` plus
      the command line, executable path and working directory), never a full
      process scan.
   3. Candidates: Neovim processes whose command line contains `--embed`; if
      none, Neovim processes with no `nvim --embed` child (a `--headless`
      Neovim, or Neovim before 0.9). A process is a Neovim if the base name of
      `argv[0]`, or of its executable with symlinks resolved, is `nvim`. macOS
      reports the executable as it was typed, so a relative one is resolved
      against the process's working directory, never Parrot's. The
      process name is not used: a symlink or wrapper changes it. A false match
      is harmless, because `serverlist()` still has to confirm the socket.
   4. Order by depth, shallowest first: with several Neovims in one pane
      (Neovim's `:terminal` running another), the outermost wins, which is the
      editor the user started in that pane.
   5. For each candidate, `listening_sockets(pid)`.
2. **Async part**: validate candidate paths concurrently, in candidate order;
   connect with `nvim-rs`, evaluate
   `map(serverlist(), 'fnamemodify(v:val, ":p")')` in one call, accept a path
   only if it appears in the list (both sides canonicalized). Neovim expands
   the entries itself because relative ones are relative to its working
   directory, not to Parrot's. `v:servername` alone is not
   enough: it returns only the first server, so a Neovim with two sockets
   would fail on the second. Accepted paths are recorded as they arrive.
3. The first accepted path in candidate order wins once every
   higher-priority candidate has answered or failed. If the budget runs out
   first, the best candidate accepted so far is returned; if none was
   accepted, `Ok(None)`.

### Edge cases

| Case | Result |
|------|--------|
| No Neovim under the pane | `Ok(None)` |
| Several Neovims under one pane | The shallowest candidate |
| Stale socket file (Neovim crashed) | Connect fails, skipped |
| Socket file unlinked while Neovim runs | Still listed with its old path; connect fails, skipped |
| A client (nvim-mcp) connected to Neovim | Accepted sockets are filtered out; one path remains |
| Neovim started with `--listen <path>` | Found: the finder reports `<path>` |
| Neovim started with a relative `--listen ./foo.sock` | Resolved against the process's working directory |
| Relative `--listen`, then `:cd` to another directory | `Ok(None)`: known limitation, the path no longer resolves to the socket. Absolute, named and default sockets are not affected |
| Neovim started with a bare name, `--listen foo.sock` | Found: Neovim binds an absolute path in its runtime directory |
| Socket path containing spaces | Kept whole: the path is the rest of the `/proc/net/unix` line |
| Neovim in its own network namespace (Linux) | Found: its own `/proc/<pid>/net/unix` is read, and path sockets accept connections across network namespaces |
| Neovim started through a symlink (`vim` → `nvim`) or a wrapper that keeps `argv[0]` | Found |
| macOS: symlink run by a relative path (`./vim`), then `:cd` | `Ok(None)` for a `--headless` Neovim: known limitation, the symlink no longer resolves. A terminal Neovim starts its server as `nvim` and is found |
| Neovim binary renamed, with `argv[0]` not `nvim` either | `Ok(None)`: known limitation, nothing identifies it as Neovim |
| A plugin in Neovim listens on another Unix socket | Not in `serverlist()`, rejected |
| Budget runs out with a lower-priority path already accepted | That path is returned |
| Process of another user, or permission denied | Skipped |
| Working directory of the process cannot be read | Its relative paths are dropped, its absolute ones kept |
| Socket query fails for one candidate | Skipped and logged at `debug`; an error only if it fails for every candidate |
| Linux kernel without `/proc/<pid>/task/<tid>/children` | ppid scan of `/proc/*/stat` |
| Not macOS or Linux | `DiscoveryError::Unsupported` |

### Platform finders

- **macOS (`MacSocketFinder`)**, through `herdr-parrot-macos`:
  - `child_pids`: `libproc::processes::pids_by_type(ProcFilter::ByParentProcess { ppid })`.
  - `listening_unix_sockets`: `libproc::proc_pid::listpidinfo::<libproc::file_info::ListFDs>`
    lists the descriptors; keep `libproc::file_info::ProcFDType::Socket`; read
    each with `libproc::file_info::pidfdinfo::<libproc::net_info::SocketFDInfo>`;
    keep `libproc::net_info::SocketInfoKind::Un` with `SO_ACCEPTCONN` set in `soi_options` (listen
    state); read the bound path from the union
    `soi_proto.pri_un.unsi_addr.ua_sun` (`unsafe`, guarded by the kind
    check); keep non-empty paths.
  - `cwd`: `libc::proc_pidinfo(pid, PROC_PIDVNODEPATHINFO, 0, …)` into a
    `libc::proc_vnodepathinfo` (`unsafe` FFI), reading `pvi_cdir`.
  - `MacSocketFinder` resolves relative paths against `cwd` and dedupes.
- **Linux (`LinuxSocketFinder`)**:
  - `child_pids`: fast path `/proc/<pid>/task/<tid>/children` for each
    thread. If that file does not exist (`ENOENT`, no `CONFIG_PROC_CHILDREN`),
    fall back to scanning `/proc/*/stat` and keeping processes whose ppid
    (field 4, read after the last `)` of the command name) is `pid`; this is
    not an error.
  - `listening_sockets`: read the links in `/proc/<pid>/fd/`, keep
    `socket:[<inode>]`; look the inodes up in `/proc/<pid>/net/unix` (the
    process's own network namespace, which may not be Parrot's); keep rows in
    listen state (`St` = `01` and `Flags` with `__SO_ACCEPTCON`, `00010000`);
    the path is the rest of the line after the seventh field, taken whole
    (it may contain spaces); skip abstract sockets (path starting with `@`);
    resolve relative paths against `/proc/<pid>/cwd`; dedupe.
  - The `/proc/<pid>/net/unix` parser is a pure function over the file's text.

### `unsafe` boundary

- The repository becomes a Cargo workspace: the root package `herdr-parrot`
  and `crates/herdr-parrot-macos`.
- The main crate keeps `unsafe_code = "forbid"` in `[lints.rust]` (and
  `#![forbid(unsafe_code)]` at the top of `lib.rs` and `main.rs`). `forbid`
  cannot be lifted by `allow` or `expect`, so any `unsafe` in the main crate
  fails to compile on every platform; no grep is needed.
- The main crate depends on `herdr-parrot-macos` only under
  `[target.'cfg(target_os = "macos")'.dependencies]`.
- CI runs on `ubuntu-latest` only for now, so CI never compiles the wrapper
  crate. Until macOS CI is restored, the wrapper crate is built, linted and
  tested locally on the owner's Mac (`cargo fmt --all --check`,
  `cargo clippy --all-targets -- -D warnings`, `cargo test`) before any F9 PR
  merges, and the PR description says so. Restoring macOS CI is a follow-up
  task in the tracker.

---

## Dependencies

Verified on crates.io on 2026-12-22 and 2026-12-23. Added to DES-001's list;
anything else is an escalation.

| Crate | Version | In | For |
|-------|---------|----|-----|
| `sysinfo` | 0.40.5 | main | command line, executable path and working directory of the descendant PIDs |
| `nvim-rs` | 0.10.0, feature `use_tokio` | main | msgpack-rpc client for `serverlist()`; it enables tokio's `full` feature set |
| `herdr-parrot-macos` | path, workspace | main, macOS only | safe macOS process and socket queries |
| `libproc` | 0.15.0 | `herdr-parrot-macos` | child PIDs, descriptor and socket listing |
| `libc` | 0.2.192 | `herdr-parrot-macos` | `proc_pidinfo` with `PROC_PIDVNODEPATHINFO` for a process's cwd |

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
Cargo.toml                    # [workspace] members = [".", "crates/herdr-parrot-macos"]
crates/herdr-parrot-macos/
  Cargo.toml
  src/lib.rs                  # child_pids, listening_unix_sockets, cwd: the only unsafe
src/nvim/
  mod.rs        # find_nvim_socket, SocketFinder, DiscoveryError, default_finder
  tree.rs       # descendant walk and candidate ordering (pure, over a PID table)
  validate.rs   # serverlist() check, best candidate on timeout
  macos.rs      # MacSocketFinder over herdr-parrot-macos
  linux.rs      # LinuxSocketFinder, /proc/net/unix and /proc/*/stat parsers
  other.rs      # UnsupportedFinder
tests/
  nvim_discovery.rs           # #[ignore]: spawns real Neovims
  fixtures/proc_net_unix.txt  # listener, accepted connections, abstract, spaces, relative, unlinked
```

---

## Feature

- **Card**: EPIC001-F9 (tracked in `docs/tracker.md`)
- **What it delivers**: `find_nvim_socket` on macOS and Linux.
- **Serves**: PRD-001/US-09
- **Depends on**: EPIC001-F1 (the Herdr client supplies `shell_pid`).
- **Acceptance**:
  - [ ] With Neovim on its default socket, with `--listen <absolute path>` and
    with `--listen <relative path>`, `find_nvim_socket` returns a path that is
    in that Neovim's `serverlist()`.
  - [ ] With a client connected to Neovim, the same single path is returned.
  - [ ] With no Neovim under the PID, it returns `None`.
  - [ ] The call returns within its end-to-end budget even when the walk is
    slow or a candidate socket never answers, returning the best accepted
    candidate if there is one.
  - [ ] CI on Linux builds, lints and tests the main crate, and the wrapper
    crate passes fmt, clippy `-D warnings` and tests locally on macOS (stated
    in the PR description) until macOS CI is restored; the main crate
    compiles with `forbid(unsafe_code)`.

### Tasks

#### T1: Workspace and macOS wrapper crate
- **What it delivers**: the Cargo workspace and `herdr-parrot-macos` with
  `child_pids`, `listening_unix_sockets` and `cwd`.
- **Design sections**: Components → `herdr-parrot-macos`; Contracts →
  Platform finders, `unsafe` boundary.
- **Acceptance**: on macOS, a test binds a listener in a temporary folder,
  connects a client, and gets exactly one path back; `cwd` of the test process
  equals `std::env::current_dir()`; `child_pids` of the test process includes
  a spawned child.

#### T2: Platform finders
- **What it delivers**: `SocketFinder` with `MacSocketFinder`,
  `LinuxSocketFinder` and `UnsupportedFinder`.
- **Design sections**: Contracts → Platform finders.
- **Acceptance**: unit tests parse the `/proc/net/unix` fixture (listen rows
  kept; accepted and abstract rows dropped; a path with spaces kept whole; a
  relative path resolved; duplicates removed) and the `/proc/*/stat` ppid
  fallback (including a command name containing `)`); on each OS a test binds
  a listener, connects a client, and gets exactly one absolute path back.

#### T3: Walk, candidates and validation
- **What it delivers**: the descendant walk, candidate ordering,
  `serverlist()` validation under the end-to-end budget, and
  `find_nvim_socket`.
- **Design sections**: Contracts → Discovery flow, Edge cases.
- **Acceptance**: unit tests on a synthetic PID table cover embed over plain
  and shallowest first; an `#[ignore]` integration test spawns
  `nvim --headless --listen <tmp>`, a relative `--listen`, and a
  default-socket Neovim with a client attached, and finds each; a socket that
  never answers does not exceed the budget, and an already accepted
  lower-priority path is returned on timeout.

---

## Decisions

| Question | Decided | Why |
|----------|---------|-----|
| How is the socket found? | Ask the OS which Unix sockets the Neovim server process listens on | Works with default and `--listen` sockets; Neovim and nvim-mcp stay unaware of Herdr. → ADR-003 |
| Name-based fallback? | None | Misses `--listen` sockets; validation handles stale files. |
| Which sockets count? | Listen state only, deduped, no abstract sockets | Accepted connections carry the listener's path. |
| Relative socket paths? | Resolved against the process's working directory | The OS reports the string passed to `bind`. |
| How is a candidate validated? | Its path is in `serverlist()`, expanded to absolute paths by Neovim, via `nvim-rs` 0.10.0 | `v:servername` returns only the first server; relative entries only make sense in Neovim's working directory. |
| Relative `--listen` after `:cd`? | Not found (`None`) | The original directory would have to be guessed, for a rare combination. |
| Time limit? | One end-to-end budget (800 ms default) around the blocking walk and validation | Bounds the caller; per-attempt limits add up past NFR-02. |
| What on timeout? | The best candidate accepted so far, else `None` | Throwing away an accepted answer helps nobody. |
| Blocking work? | `spawn_blocking`, JoinError mapped to an error | The process walk and `/proc` reads block. |
| How narrow is the process refresh? | Only the descendants of `shell_pid` | A full scan costs tens of ms. sysinfo has no children query, so the platform probe adds `child_pids`. |
| Linux without `children`? | Fall back to a `/proc/*/stat` ppid scan | `CONFIG_PROC_CHILDREN` is common but not guaranteed. |
| Where does `unsafe` live? | Only in the `herdr-parrot-macos` workspace crate; the main crate keeps `forbid` | `forbid` cannot be overridden; a grep has gaps. |
| macOS working directory? | `libc::proc_pidinfo` with `PROC_PIDVNODEPATHINFO` | libproc 0.15.0's `pidcwd` is not implemented on macOS. |
| Other operating systems? | `UnsupportedFinder` returns `DiscoveryError::Unsupported` | The crate still builds everywhere; discovery fails clearly. |
| Several Neovims in one pane? | The shallowest | The editor the user started, not one inside its `:terminal`. |

---

## References

- [libproc 0.15.0](https://docs.rs/libproc/0.15.0)
- [libc: proc_pidinfo on Apple targets](https://docs.rs/libc/0.2.192)
- [sysinfo 0.40.5](https://docs.rs/sysinfo/0.40.5)
- [nvim-rs 0.10.0](https://docs.rs/nvim-rs/0.10.0)
- [proc(5): /proc/net/unix, /proc/pid/stat, children](https://man7.org/linux/man-pages/man5/proc.5.html)

## Related Documents

- [PRD-001](../prds/PRD-001-voice-control-for-herdr-agents.md)
- [DES-001: Foundation](DES-001-foundation.md)
- [ADR-003: Neovim socket discovery by process](../adr/ADR-003-nvim-socket-discovery-by-process.md)
- [Tracker](../tracker.md)
