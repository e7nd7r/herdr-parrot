---
title: "ADR-003: Discover a pane's Neovim socket by asking the process, not by convention"
date: 2026-12-22
status: proposed          # proposed while its PR is open; accepted at merge, then never changed
design: DES-003           # the design that made this decision
supersedes: []            # earlier ADRs this one replaces
---

# ADR-003: Discover a pane's Neovim socket by asking the process, not by convention

## Context

A later integration (nvim-mcp) needs the RPC socket of the Neovim running in a
Herdr pane. Facts, verified on the development machine (macOS, Neovim 0.13.0,
Herdr 0.7.5):

- Herdr's `pane.process_info` gives the pane's `shell_pid` and its
  `foreground_processes` (pid, name, argv). There is no single "pane PID".
- Neovim 0.9+ in a terminal runs as two processes: a TUI client and a child
  started with `--embed`, which owns the RPC server socket. A `--headless`
  Neovim is a single process that owns its socket.
- Without `--listen`, Neovim creates a socket at an unpredictable path:
  `$TMPDIR/nvim.$USER/<random>/nvim.<pid>.0` on macOS, usually
  `$XDG_RUNTIME_DIR/nvim.<pid>.0` on Linux.
- With `--listen <path>`, that default socket is not created at all, so any
  lookup by name finds nothing.
- Neovim has no CLI or API that lists other instances' sockets;
  `serverlist()` returns only the calling instance's.
- The OS knows which Unix sockets a process holds and their bound paths
  (`lsof -a -U -p <pid>` on macOS, `/proc/<pid>/fd` and `/proc/net/unix` on
  Linux). The listening socket is identified by its listen state, not by
  having a path: a socket accepted from a connected client carries the
  listener's path too (re-verified on macOS with a client attached: two
  sockets, one path).

## Options considered

- **Ask the OS which Unix sockets the Neovim process listens on** — works for
  default and custom paths; needs one implementation per OS.
- **Look the socket up by its conventional name** (`nvim.<pid>.0`) — portable
  and simple, but breaks whenever `--listen` is used and depends on Neovim's
  undocumented directory layout.
- **Have Neovim or nvim-mcp announce the socket** (environment variable,
  plugin, `--listen` to a known path) — reliable, but makes Neovim and
  nvim-mcp aware of Herdr and requires changes to the user's editor setup.

## Decision

Find the socket by asking the OS which Unix sockets the Neovim server process
holds and keeping those in listen state, whatever their path. The OS query
sits behind a small `SocketFinder` trait with one implementation per OS,
chosen at compile time (macOS through `libproc`, Linux through `/proc`).
There is no name-based fallback. Every candidate is validated by connecting
and checking that its path is in Neovim's `serverlist()` before it is
returned. Neovim and nvim-mcp stay unaware of Herdr: no environment variables, no
plugin, no change to how the user starts Neovim.

## Consequences

- Works with the default socket and with any `--listen` path.
- Two OS-specific implementations to maintain, kept behind one trait.
- On macOS the socket path comes from a C union in `libproc` and the working
  directory from `proc_pidinfo`, so a few calls need `unsafe`. They live in a
  small macOS-only workspace crate that exposes safe functions; the main crate
  keeps `unsafe_code = "forbid"`.
- A process the OS will not describe (another user's, or permission denied)
  yields no socket rather than an error.
- Windows (named pipes) is out of scope.
- Revisit if Neovim gains a way to list instances' servers, or if a supported
  OS stops exposing a process's socket paths.
