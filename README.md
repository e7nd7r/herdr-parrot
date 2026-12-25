# herdr-parrot

A remote [Model Context Protocol](https://modelcontextprotocol.io) server for the coding agents
running in Herdr, built with the official Rust SDK ([`rmcp`](https://crates.io/crates/rmcp)). It
serves MCP over streamable HTTP on loopback, for a tunnel to expose over HTTPS. Clients sign in with
OAuth, approved by a one-time code from the laptop's terminal.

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
