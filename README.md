# herdr-parrot

A [Model Context Protocol](https://modelcontextprotocol.io) server for Herdr, built with the
official Rust SDK ([`rmcp`](https://crates.io/crates/rmcp)). It speaks MCP over stdio.

## Tools

| Tool   | Description                         |
| ------ | ----------------------------------- |
| `echo` | Returns the given `text` unchanged. |

## Development

```sh
cargo build
cargo test
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
```

Logs go to stderr (stdout is reserved for the protocol); control them with `RUST_LOG`,
e.g. `RUST_LOG=debug`.

## Using it from an MCP client

```sh
cargo build --release
claude mcp add herdr-parrot -- "$(pwd)/target/release/herdr-parrot"
```
