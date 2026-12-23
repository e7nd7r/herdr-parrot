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
| EPIC001-F4: Prompting and agreed names | US-03 | — | open |
| EPIC001-F5: Answering agents' questions | US-06 | — | open |
| EPIC001-F6: Organizing workspaces | US-04 | — | open |
| EPIC001-F7: Push alerts | US-07 | — | open |
| EPIC001-F8: OAuth sign-in with a one-time code | US-08, US-05 AC-1/AC-2, NFR-01 | [DES-002](designs/DES-002-oauth.md) | designed |
| EPIC001-F9: Neovim socket discovery | US-09 | [DES-003](designs/DES-003-nvim-socket-discovery.md) | in-progress |

## EPIC001-F1 tasks

| Task | Status |
|------|--------|
| T1: Herdr client | done |
| T2: Configuration and token | done |
| T3: HTTP and authentication | done |
| T4: MCP handler and status tool | done |
| T5: Deployment guide and walking-skeleton demo | in-progress |
| Manual check 3: plain `http://` on the public host from the phone on cellular gets no answer from Parrot (port 8787 on the LAN and Tailscale addresses, and `https` without a token, already pass) | open |
| Manual check 5: `rotate-token` plus reconnecting both clients takes under 5 minutes, and the old token gets `401` | open |

## EPIC001-F8 tasks

Filled in when DES-002 is approved.

## EPIC001-F9 tasks

| Task | Status |
|------|--------|
| T1: Workspace and macOS wrapper crate | done |
| T2: Platform finders | done |
| T3: Walk, candidates and validation | done |
| Restore macOS CI (`macos-latest` in the CI matrix) so CI builds, lints and tests `herdr-parrot-macos` | open |
