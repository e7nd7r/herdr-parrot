---
title: "PRD-001: Voice control for Herdr agents"
date: 2026-12-13
status: in-design        # draft -> agreed -> in-design -> committed -> accepted
servedBy: EPIC-001       # tracked in docs/tracker.md
designs: [DES-001, DES-002, DES-003, DES-004]  # DES-XXX per design session, appended by /dev-design
changelog:
  - 2026-12-13: Moved into the repo from a Claude Doc; stories numbered US-01..US-07
  - 2026-12-13: Acceptance criteria for US-01..US-07; NFR-01 security, NFR-02 responsiveness, NFR-03 spoken brevity
  - 2026-12-13: Spoken names are agreed with the user (US-03 AC-4, AC-5); open question on names closed
  - 2026-12-13: Rearranging deferred (US-04); no wait limit, the assistant schedules rechecks (US-03 AC-2, AC-6)
  - 2026-12-13: Workspace allowlist dropped from NFR-01
  - 2026-12-13: Stdio port criterion dropped from NFR-01 (transport is a design decision); served by EPIC-001, DES-001 started
  - 2026-12-22: US-08 OAuth sign-in (DES-002) and US-09 Neovim discovery (DES-003) added after DES-001 review round 1
  - 2026-12-23: US-08 AC-1 covers sign-in with only the URL (CIMD) and Claude Code; US-05 and NFR-01 traced to DES-002 as well
  - 2026-12-23: In design: DES-001, DES-002 and DES-003 approved; US-01..US-04, US-06, US-07 and NFR-03 still open
  - 2026-12-23: US-09 traced to EPIC001-F9 tasks T1 to T3; a relative `--listen` path followed by `:cd` is a known limitation (DES-003)
  - 2026-12-23: EPIC001-F1 in progress: US-05 AC-3, NFR-01 and NFR-02 (diagnostic call) built under DES-001; verdicts wait for the demo through the tunnel
  - 2026-12-23: EPIC001-F8 in progress: US-08, US-05 AC-1/AC-2 (sign-in) and NFR-01 built under DES-002; verdicts wait for the sign-in demo with both clients
  - 2026-12-23: DES-004 designs EPIC001-F6: US-04 and US-03 AC-4/AC-5 (agreed names move from F4 to F6)
  - 2026-12-23: US-10 "Arrange panes by voice" added for EPIC001-F10 (layout control split out of F6); Deferred narrowed to reordering workspaces and tabs, and saved layouts
  - 2026-12-23: DES-004 iteration 2 after owner review round 1: names resolve from Herdr on every call (ADR-007); US-03 and US-04 criteria unchanged
  - 2026-12-23: DES-004 iterations 3 to 5 after blind reviews: explicit kinds, close previews that follow Herdr's rules (last pane closes the workspace, worktree groups), polled agent readiness; US-03 and US-04 criteria unchanged
  - 2026-12-24: DES-004 approved (iteration 6)
  - 2026-12-24: EPIC001-F6 in progress: US-04 AC-1 to AC-3 and the listing of unnamed agents (US-03 AC-4) built under DES-004; US-04 AC-4 and the rest of US-03 AC-4/AC-5 follow in later tasks
---

# PRD-001: Voice control for Herdr agents

## Problem

Herdr Parrot lets me talk by voice to the coding agents running in my Herdr
workspaces, from my phone or my laptop, without touching the keyboard.

Today I juggle several agents by switching panes by hand. I want to check on
them, give them instructions and organize my workspaces just by talking,
whether I'm at my desk or away from it.

## Personas

- **User** — one user: me, a software engineer running several coding agents at
  once in Herdr.

## Stories

The first version gets me hands-free with my agents, for example while driving.

### US-01: Hear what my agents are doing
As a user, I want to ask "what are my agents doing?" so that I hear which ones
are working, finished, or waiting for me.

**Acceptance criteria**
- [ ] AC-1: Given agents running in several workspaces, when I ask "what are my
  agents doing?", then I hear each one by its spoken name with its state:
  working, finished, or waiting for me.
- [ ] AC-2: Given no agents are running, when I ask, then I hear that none are
  running.
- [ ] AC-3: Given Herdr is not running, when I ask, then I hear that Herdr can't
  be reached, not silence or an error dump.

### US-02: Hear an agent's last message
As a user, I want to hear what a specific agent last said, summarized in plain
conversational words, so that I can decide what to do next without looking at
the screen.

**Acceptance criteria**
- [ ] AC-1: Given "backend" has replied, when I ask what backend last said, then
  I hear its reply summarized in at most 3 spoken sentences, with no code, paths
  or ids read out character by character.
- [ ] AC-2: Given I say a name no agent has, then I hear the names that exist.
- [ ] AC-3: Given a name matches two agents, then I am asked which one I mean.

### US-03: Prompt an agent by a spoken name
As a user, I want to send a prompt to an agent by a name I can say out loud,
like "backend", and hear its reply so that I can steer it hands-free.

**Acceptance criteria**
- [ ] AC-1: Given "backend" is idle, when I say "tell backend to run the tests",
  then the prompt appears in backend's pane and the agent starts working.
- [ ] AC-2: When I send a prompt, then I hear right away that it was sent and
  the agent is working; the conversation never waits on the agent to finish.
- [ ] AC-3: Given backend is busy, when I prompt it, then I am told it is busy
  and asked whether to send anyway.
- [ ] AC-4: Given an agent has no agreed name, when it first comes up, then the
  assistant proposes a name and asks me; the name is used only after I agree
  (or give another), and it then shows on that agent in Herdr.
- [ ] AC-5: Given an agent already has an agreed name, then the assistant uses
  that name and never renames it without asking me first.
- [ ] AC-6: Given I sent a prompt, then the assistant checks back on the agent
  on its own schedule and, once the agent has finished or is waiting for me,
  tells me, with its reply summarized as in US-02.

**Notes**
- Names are always agreed with me, never picked by the assistant alone. The MCP
  server's instructions to the assistant must establish this rule, so it holds
  in every client (Claude Code and the Claude app) without my repeating it.
- There is no wait limit: the assistant acts as an orchestrator that schedules
  its own rechecks of an agent's status rather than holding the conversation
  until the agent finishes.
- AC-4 and AC-5 (agreed names) are served by EPIC001-F6 (DES-004); AC-1 to
  AC-3 and AC-6 by EPIC001-F4.

### US-04: Organize workspaces by voice
As a user, I want to organize my workspaces, tabs, panes and agents by voice
(create, rename, switch to and close them), with a confirmation
before anything is closed, so that I can set up and move between my work
without the keyboard.

**Acceptance criteria**
- [ ] AC-1: When I ask to create a workspace, tab or pane, then it appears in
  Herdr with the name I gave.
- [ ] AC-2: When I rename something, then the new name shows in Herdr and works
  as its spoken name from then on.
- [ ] AC-3: When I ask to switch to something, then it is in front on the laptop.
- [ ] AC-4: When I ask to close something, then I hear exactly what will close,
  including any agent still working, and it closes only after I say yes; a no,
  or no answer, closes nothing.

### US-05: Reach my agents from phone and laptop, and only I can
As a user, I want to use this from my phone and my laptop, and only I can reach
my agents, so that nobody else can send them commands.

**Acceptance criteria**
- [ ] AC-1: From Claude Code on the laptop, US-01 to US-04 work.
- [ ] AC-2: From the Claude app's voice mode on my phone, on cellular and away
  from home, US-01 to US-04 work.
- [ ] AC-3: Someone without my credentials cannot list or command agents, to the
  bar set by NFR-01.

### US-06: Answer an agent's question by voice
As a user, when an agent asks me a question or needs permission, I want to hear
it rephrased as a simple question and answer it by voice, so that the agent
doesn't sit waiting until I'm back at the screen. The assistant never answers or
decides for me.

**Acceptance criteria**
- [ ] AC-1: Given an agent is asking a question or for permission, when I check
  status, then I hear it as waiting for me, and its question as one plain
  question with the choices it offers.
- [ ] AC-2: For a permission request, I hear the exact action (the command or
  file), not only "it needs permission".
- [ ] AC-3: When I answer, then the agent receives my answer and carries on.
- [ ] AC-4: Given I don't answer, then the agent is still waiting afterwards;
  nothing was answered for me.

### US-07: Get a push notification when an agent needs me
As a user, I want a push notification on my phone when an agent finishes or gets
blocked, even when I'm not talking to the assistant, so that I know right away
that an agent needs me.

**Acceptance criteria**
- [ ] AC-1: Given my phone is locked and no conversation is open, when an agent
  finishes, then a notification naming the agent arrives within 30 seconds.
- [ ] AC-2: When an agent becomes blocked, then the notification says it needs
  me, with a summary of what it is asking.
- [ ] AC-3: One notification per change of state; an agent that stays blocked
  does not keep notifying.

### US-08: Sign in the Claude app once, approved from my laptop
As a user, I want to connect the Claude app to Parrot through a normal sign-in
that I approve with a code shown on my laptop, so that the app connects
without pasting secret headers and nobody can sign in without access to my
laptop.

**Acceptance criteria**
- [ ] AC-1: Given I add Parrot as a custom connector in the Claude app with
  only its URL, when I sign in and enter the code from my laptop's terminal,
  then the connector works and status calls answer. The same holds for Claude
  Code on the laptop.
- [ ] AC-2: Given someone opens the sign-in page without a current code from
  my laptop, then they cannot complete sign-in; a code works only once and
  only for a few minutes.
- [ ] AC-3: When I revoke access from the laptop, then every signed-in client
  stops working immediately and must sign in again.

### US-09: Reach the Neovim in an agent's pane
As a user, I want Parrot to find the Neovim editor running in a Herdr pane,
however I started it, so that editor tools (such as nvim-mcp) can work on what
I have open without my configuring sockets or changing my Neovim setup.

**Acceptance criteria**
- [ ] AC-1: Given a pane where I started Neovim normally, when Parrot looks for
  it, then it finds that Neovim's connection with no change to my Neovim
  configuration.
- [ ] AC-2: Given I started Neovim with `--listen <path>`, then Parrot finds
  that path.
- [ ] AC-3: Given a pane with no Neovim, then Parrot reports that there is
  none, not an error.

**Notes**
- Works on macOS and Linux; Windows is out of scope.
- What uses the connection (an editor tool exposed to the assistant) is a
  later story.

### US-10: Arrange panes by voice
As a user, I want to arrange the panes inside my tabs by voice (resize, swap,
reposition, move and zoom them), so that I can lay out my work without the
keyboard.

**Acceptance criteria** (draft)
- [ ] AC-1: When I ask to resize a pane to a ratio (for example "make backend
  a third of the width"), then its split takes that ratio.
- [ ] AC-2: When I ask to swap two panes, then each takes the other's place.
- [ ] AC-3: When I ask to move a pane to another position inside its tab
  (for example "put tests below the editor"), then it is there afterwards.
- [ ] AC-4: When I ask to move a pane to another tab, then it moves there;
  given an agent is running in that pane, then I am told it can't be moved
  while the agent runs, and nothing moves.
- [ ] AC-5: When I ask to zoom a pane, then it fills its tab; when I ask to
  unzoom, then the layout is as before.

**Notes**
- Designed later as DES-005 (EPIC001-F10). Refusing to move a pane with a
  running agent is temporary: Herdr's `pane.move` is reported to kill the
  agent in the moved pane.

## Non-functional Requirements

### NFR-01: Security of the exposed endpoint
Reaching the agents from the phone means exposing an endpoint beyond the
laptop. Herdr's own socket has no authentication, so Herdr Parrot is the only
gate between that endpoint and agents that can run commands on my machine.

**Acceptance criteria**
- [ ] AC-1: Every request without valid credentials is rejected and no Herdr
  command runs — checked by a test calling each tool with no credentials and
  with wrong ones.
- [ ] AC-2: The endpoint is reachable only over HTTPS; plain HTTP from outside
  the laptop gets no response — checked by trying both from the phone network.
- [ ] AC-3: Credentials never appear in the repo, logs or tool output — checked
  by a secret scan in CI and a grep of a session's logs.
- [ ] AC-4: Credentials can be revoked and replaced in under 5 minutes without a
  rebuild — checked by rotating them once during acceptance.

### NFR-02: Responsiveness
Voice replies stall if a tool call is slow.

**Acceptance criteria**
- [ ] AC-1: Status and readout calls answer in under 1 second at p95 against a
  live Herdr — checked by timing in an integration test.

### NFR-03: Spoken brevity
Everything a tool returns ends up spoken, so it must stay short.

**Acceptance criteria**
- [ ] AC-1: Every tool result stays under a size limit (**TBD**, see Open
  Questions) — checked by a test on each tool's output size.

## Deferred

- Reordering workspaces and tabs, and saved layouts: not critical for the
  first version. Arranging panes is US-10.
- Direct voice commands to jump to an agent and dictate straight to it, with no
  assistant in between.
- Reading documents and other files my agents produce, right on my phone.
- Controlling agents outside Herdr, or sharing access with other people.

## Non-Goals

_None stated yet._

## Open Questions

- US-03 AC-6 assumes the assistant can schedule its own rechecks in each
  client. Claude Code can; whether the Claude app's voice mode can is not yet
  validated.
- NFR-03: the size limit for a tool result (words or lines).
- US-06 depends on Herdr letting a client see an agent's pending question and
  send an answer. Validated on Herdr 0.7.5 with Claude Code for folder-trust,
  bash-permission and multiple-choice questions (see
  `docs/research/technical-notes.md`). Other agent kinds are not yet checked.

## Status
| Item | Design | Served by | Verdict | Fix cards |
|------|--------|-----------|---------|-----------|
| US-01 | — (open) | — | — | — |
| US-02 | — (open) | — | — | — |
| US-03 | DES-004 (AC-4, AC-5) | EPIC001-F6 (AC-4, AC-5) | — | — |
| US-04 | DES-004 | EPIC001-F6 | — | — |
| US-05 | DES-001 (AC-3), DES-002 (AC-1, AC-2 under OAuth) | EPIC001-F1, EPIC001-F8 | — | — |
| US-06 | — (open) | — | — | — |
| US-07 | — (open) | — | — | — |
| US-08 | DES-002 | EPIC001-F8 (T1, T2, T3, T4) | — | — |
| US-09 | DES-003 | EPIC001-F9 (T1, T2, T3) | — | — |
| US-10 | — (open) | — | — | — |
| NFR-01 | DES-001, DES-002 | EPIC001-F1, EPIC001-F8 | — | — |
| NFR-02 | DES-001 | EPIC001-F1 | — | — |
| NFR-03 | — (open) | — | — | — |
