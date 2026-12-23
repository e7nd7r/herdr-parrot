# herdr-parrot

A remote [Model Context Protocol](https://modelcontextprotocol.io) server for the coding agents
running in Herdr, built with the official Rust SDK ([`rmcp`](https://crates.io/crates/rmcp)). It
serves MCP over streamable HTTP on loopback, behind a bearer token, for a tunnel to expose over
HTTPS.

## Quick start

```sh
cargo install --locked --path .
herdr-parrot init     # creates ~/.config/herdr-parrot and prints the token once
herdr-parrot serve    # listens on 127.0.0.1:8787
```

[docs/deploy.md](docs/deploy.md) covers the tunnel, connecting Claude Code and the Claude app, and
rotating the token.

## Tools

| Tool            | Description                                                  |
| --------------- | ------------------------------------------------------------ |
| `parrot_status` | Says whether Herdr is reachable, and how many agents it has. |

## Development

```sh
cargo build
cargo test
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
```

Tests run against a scripted stand-in for Herdr's socket and never touch a real one. Logs go to
stderr; control them with `RUST_LOG`, e.g. `RUST_LOG=debug`.
