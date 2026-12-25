# herdr-parrot

A remote [Model Context Protocol](https://modelcontextprotocol.io) server for the coding agents
running in Herdr, built with the official Rust SDK ([`rmcp`](https://crates.io/crates/rmcp)). It
serves MCP over streamable HTTP on loopback, for a tunnel to expose over HTTPS. Clients sign in with
OAuth, approved by a one-time code from the laptop's terminal.

> **Status: on hold since December 2026.** What is listed under [Tools](#tools) works, but the
> project is not finished. [Why it is on hold](#why-it-is-on-hold) explains the decision.

## Why it is on hold

The goal was to follow and steer several coding agents by voice, from a phone or a laptop
([PRD-001](docs/prds/PRD-001-voice-control-for-herdr-agents.md)). The server, the sign-in and the
tools that organize workspaces came first. Reading an agent's messages and sending it prompts were
still to be built.

Then a Claude Code Remote Control session on the same laptop turned out to do most of that already.
In a first trial it ran Herdr's own commands to list the agents, read a pane, send an agent a prompt
and open a tab, with no server to maintain.

| | Remote Control session | herdr-parrot |
| --- | --- | --- |
| See, read and prompt agents | Works today | Sees them; reading and prompting not built |
| Organize workspaces | Runs Herdr's commands | Create, rename and switch; closing not built |
| Setup | Desktop app open, a folder and an approval | A server and a tunnel, then one sign-in |
| Access it gives | A shell on the laptop | Only the tools listed below |
| Answers | Whole screens of text | Short sentences, written to be spoken |
| Alerts when an agent needs attention | Not tried | Not built |

What is left for herdr-parrot is narrower access, shorter answers and possibly alerts. That is not
enough today to justify maintaining a separate project. Using the session day to day will show which
gaps matter, and the project can continue from there.

### What I learned

- **Check what the platform already offers before building.** The PRD did not compare the idea with
  existing options. That comparison is now part of how I review a PRD.
- **Build the riskiest and most useful part first.** Talking to an agent was the core of the idea,
  and it was scheduled after organizing workspaces.
- **Blind reviews pay off.** Reviewers who had not seen earlier comments found real problems, such
  as parallel calls passing the pane limit and repeating names.

The [tracker](docs/tracker.md) has the state of each feature, and [docs](docs) has the designs and
the decision records.

## Quick start

The project's commands are [`just`](https://just.systems) recipes (`brew install just`); `just`
alone lists them.

```sh
just install
herdr-parrot init         # creates ~/.config/herdr-parrot; set public_url in its config.toml
herdr-parrot serve        # listens on 127.0.0.1:8787
herdr-parrot auth code    # prints the code that approves a sign-in
herdr-parrot auth revoke  # signs every client out
```

[docs/deploy.md](docs/deploy.md) covers the tunnel, running at login on macOS, connecting Claude
Code and the Claude app, and signing clients out.

## Tools

| Tool            | Description                                                                                                 |
| --------------- | ----------------------------------------------------------------------------------------------------------- |
| `list`          | Lists the workspaces, tabs, panes and agents open in Herdr, or those of one `workspace` or one `tab` of it. |
| `create`        | Creates a workspace in a folder, a tab, or a pane next to another one, with a given name.                   |
| `rename`        | Renames a workspace, tab or pane.                                                                           |
| `switch_to`     | Brings a workspace, tab, pane or agent to the front.                                                        |
| `parrot_status` | Says whether Herdr is reachable, and how many agents it has.                                                |

## Development

```sh
just check    # formatting, clippy and tests; run it before pushing
just fmt      # formats the code
just lint
just test
just update-snapshots  # records Herdr's replies again, from a throwaway Herdr; run it after an upgrade
```

Tests run against a scripted stand-in for Herdr's socket and never touch a real one. Logs go to
stderr; control them with `RUST_LOG`, e.g. `RUST_LOG=debug`.
