# Deploying Herdr Parrot

Parrot runs on the laptop next to Herdr and listens on loopback only. A tunnel
in front of it provides public HTTPS. Anyone who holds the token can type into
your agents, so treat it like an SSH private key.

## 1. Install and create the token

```sh
cargo install --locked --path .
herdr-parrot init
```

`init` creates `~/.config/herdr-parrot/` and prints the token once:

| File | Content |
|------|---------|
| `config.toml` | settings, no secrets; safe to keep with your dotfiles |
| `credentials` | the token, mode 0600; never commit it |

`serve` refuses to start if other users could read `credentials`, or if the
folder's mode is not 0700.

## 2. Start a tunnel

Any tunnel or reverse proxy that terminates TLS and forwards to
`127.0.0.1:8787` works, as long as its hostname is stable. With Tailscale:

```sh
tailscale funnel --bg 8787
tailscale funnel status      # shows the public https address
```

Put that address in `~/.config/herdr-parrot/config.toml`:

```toml
public_url = "https://laptop.example.ts.net"
```

Parrot answers only to this host, to the names in `allowed_hosts` and to
loopback. A second tunnel goes in `allowed_hosts`, as a hostname without
scheme or port.

Any setting can be overridden for one run with an environment variable, for
example `HERDR_PARROT_LISTEN=127.0.0.1:9000`.

## 3. Serve

```sh
herdr-parrot serve
```

It runs until Ctrl-C and must be running for any client to work. Settings are
read at startup, so restart it after editing `config.toml`; a rotated token
needs no restart. `HERDR_SOCKET_PATH` selects a Herdr socket other than
`~/.config/herdr/herdr.sock`.

## 4. Connect the clients

**Claude Code**: add the server to `~/.claude.json`. Do not put the token in a
project's `.mcp.json`, which is usually committed.

```json
{
  "mcpServers": {
    "herdr-parrot": {
      "type": "http",
      "url": "https://laptop.example.ts.net/mcp",
      "headers": { "Authorization": "Bearer <token>" }
    }
  }
}
```

**Claude app**: Settings → Connectors → Add custom connector, with the URL
`https://laptop.example.ts.net/mcp` and a request header `authorization` with
the value `Bearer <token>`. Not every account is offered the header field;
without it the app cannot connect.

Then ask the assistant to check Parrot's status. It should answer like "Herdr
0.7.5 is reachable on protocol 17, with 8 agents."

## Rotate the token

```sh
herdr-parrot rotate-token
```

The old token stops working on the next request. Paste the new one into Claude
Code's configuration, and remove and add the Claude app's connector again.

## Measure the latency

Time 40 status calls through the tunnel and print the 95th percentile, in
seconds. The token is passed through a file descriptor, so it does not show in
the process list.

```sh
URL=https://laptop.example.ts.net/mcp
auth() { sed -n 's/^token = "\(.*\)"$/Authorization: Bearer \1/p' ~/.config/herdr-parrot/credentials; }
for _ in $(seq 40); do
  curl --silent --output /dev/null --write-out '%{http_code} %{time_total}\n' \
    --header @<(auth) \
    --header 'Content-Type: application/json' \
    --header 'Accept: application/json, text/event-stream' \
    --data '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"parrot_status","arguments":{}}}' \
    "$URL"
done | sort -k2 -n |
  awk '$1 != 200 { failed++ } NR == 38 { p95 = $2 } END { print "p95 " p95 " s, " failed + 0 " failed" }'
```

## Troubleshooting

| Symptom | Cause |
|---------|-------|
| `421` | The host is neither `public_url`'s nor in `allowed_hosts`. The log names the host that was refused. |
| `403` | A browser page on another site sent the request. |
| `401` | The token is missing or wrong, or `credentials` is unreadable. |
| `405` on `GET` | Expected: Parrot keeps no sessions and offers no event stream. |
| "Herdr isn't running on the laptop." | Herdr is stopped, or uses another socket. |

Logs go to stderr; `RUST_LOG=debug` shows more. The HTTP and MCP libraries are
capped at warnings whatever `RUST_LOG` says, because below that they log
message bodies.
