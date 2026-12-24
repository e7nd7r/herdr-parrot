# Tracker

The epic, its features and their tasks. Update it when a feature or task
changes state.

Status values: `open` · `in-design` · `designed` · `in-progress` · `done` ·
`accepted` · `deferred`.

## EPIC-001: Voice control for Herdr agents

- **PRD**: [PRD-001](prds/PRD-001-voice-control-for-herdr-agents.md)
- **Research**: [technical notes](research/technical-notes.md)

| Feature | Serves | Design | Status |
|---------|--------|--------|--------|
| EPIC001-F1: Foundation — remote MCP endpoint with auth, reaching Herdr | NFR-01, NFR-02, US-05 AC-3 | [DES-001](designs/DES-001-foundation.md) | in-progress |
| EPIC001-F2: Agent status | US-01 | — | open |
| EPIC001-F3: Readout of an agent's last message | US-02 | — | open |
| EPIC001-F4: Prompting | US-03 AC-1–AC-3, AC-6 | — | open |
| EPIC001-F5: Answering agents' questions | US-06 | — | open |
| EPIC001-F6: Organizing workspaces | US-04, US-03 AC-4/AC-5 | [DES-004](designs/DES-004-workspaces-by-voice.md) | in-progress |
| EPIC001-F7: Push alerts | US-07 | — | open |
| EPIC001-F8: OAuth sign-in with a one-time code | US-08, US-05 AC-1/AC-2, NFR-01 | [DES-002](designs/DES-002-oauth.md) | in-progress |
| EPIC001-F9: Neovim socket discovery | US-09 | [DES-003](designs/DES-003-nvim-socket-discovery.md) | in-progress |
| EPIC001-F10: Arranging panes | US-10 | — | open |

## EPIC001-F1 tasks

| Task | Status |
|------|--------|
| T1: Herdr client | done |
| T2: Configuration and token | done |
| T3: HTTP and authentication | done |
| T4: MCP handler and status tool | done |
| T5: Deployment guide and walking-skeleton demo | done |
| Manual check 3: no answer from Parrot over plain HTTP or on the laptop's own address (port 80 on the public host gets a 302 to `https` from the Funnel edge; port 8787 on the LAN and Tailscale addresses refuses connections) | done |
| Manual check 5: `rotate-token` plus reconnecting both clients in under 5 minutes; the old token is refused at once | done |
| macOS LaunchAgent for `serve` and a `justfile` for the project's commands | in-progress |

## EPIC001-F6 tasks

| Task | Status |
|------|--------|
| T1: Tool errors, target resolution and `list` | in-progress |
| T2: `create`, `rename` and `switch_to` | open |
| T3: Generic confirmation codes and `close` | open |
| T4: `start_agent`, `name_agent`, settings and server instructions | open |

## EPIC001-F8 tasks

| Task | Status |
|------|--------|
| T1: Discovery, `public_url` and access tokens | in-progress |
| T2: CIMD and redirect rules | in-progress |
| T3: `/authorize`, the sign-in code and `control.sock` | in-progress |
| T4: `/token`, refresh families, revocation and migration | in-progress |

## EPIC001-F9 tasks

| Task | Status |
|------|--------|
| T1: Workspace and macOS wrapper crate | done |
| T2: Platform finders | done |
| T3: Walk, candidates and validation | done |
| Restore macOS CI (`macos-latest` in the CI matrix) so CI builds, lints and tests `herdr-parrot-macos` | open |
