# Deploying Herdr Parrot

Parrot runs on the laptop next to Herdr and listens on loopback only. A tunnel
in front of it provides public HTTPS. Clients sign in with OAuth, and you
approve each sign-in with a code from the laptop's terminal. Whoever is signed
in can type into your agents.

## 1. Install

```sh
cargo install --locked --path .
herdr-parrot init
```

`init` creates `~/.config/herdr-parrot/`:

| File | Content |
|------|---------|
| `config.toml` | settings, no secrets; safe to keep with your dotfiles |
| `signing.key` | the key that signs access tokens, mode 0600; never commit it |
| `tokens.json` | hashes of the refresh tokens in use, mode 0600 |

`state.lock` and, while the server runs, `control.sock` appear there too.
`serve` refuses to start if other users could reach the folder or either secret
file.

**Moving from the static token**: run `herdr-parrot init --force` once. It
creates the new files and deletes `credentials`. Then remove the
`Authorization` header from your clients' configuration.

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

`serve` does not start without it: clients are told to sign in at this address,
and tokens are valid only for it. Changing it signs every client out.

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
read at startup, so restart it after editing `config.toml`; signed-in clients
stay signed in. `HERDR_SOCKET_PATH` selects a Herdr socket other than
`~/.config/herdr/herdr.sock`.

## 4. Connect the clients

Both clients need only the URL. When one asks you to sign in, a page names the
app and where the result goes. Check both, then get a code on the laptop:

```sh
herdr-parrot auth code       # prints e.g. K7Q2-M9XD
```

Type it on the page and approve. A code works once, for 5 minutes, and allows 5
guesses. A client stays signed in as long as it is used at least once every 30
days.

**Claude app**: on claude.ai or in the app, Settings → Connectors → Add custom
connector, with the URL `https://laptop.example.ts.net/mcp`. Leave the OAuth
client fields empty. Then choose Connect. The page must say that the result goes
to `claude.ai`.

**Claude Code**:

```sh
claude mcp add --transport http herdr-parrot https://laptop.example.ts.net/mcp
```

Then run `/mcp` inside Claude Code, choose `herdr-parrot` and authenticate. The
page says that the result goes to a port on `localhost` and warns that any
program on the computer could be listening there: approve only if you just
started the sign-in yourself.

Then ask the assistant to check Parrot's status. It should answer like "Herdr
0.7.5 is reachable on protocol 17, with 8 agents."

## Sign every client out

```sh
herdr-parrot auth revoke
```

Every client stops working on its next request and must sign in again. Use it
when a phone is lost. It works whether or not the server is running.

## Measure the latency

Time 40 status calls through the tunnel and print the 95th percentile, in
seconds. The script signs an access token of its own with `signing.key`, valid
for 5 minutes, and passes it through a file descriptor, so that neither shows in
the process list.

```sh
URL=https://laptop.example.ts.net/mcp
auth() {
  python3 - "$URL" <<'EOF'
import base64, hashlib, hmac, json, pathlib, sys, time
b64 = lambda data: base64.urlsafe_b64encode(data).rstrip(b"=")
key = bytes.fromhex((pathlib.Path.home() / ".config/herdr-parrot/signing.key").read_text())
url, now = sys.argv[1], int(time.time())
claims = {"iss": url.removesuffix("/mcp"), "aud": url, "client_id": "latency", "iat": now, "exp": now + 300}
payload = b64(json.dumps(claims).encode())
mac = b64(hmac.new(key, payload, hashlib.sha256).digest())
print("Authorization: Bearer " + (payload + b"." + mac).decode())
EOF
}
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
| `401` | The client is not signed in, its sign-in was revoked, or `signing.key` is unreadable. |
| The page says the app is not accepted | Its host is not in `oauth_client_hosts`, or Parrot could not fetch its description. The log says which host failed. |
| "That code is not valid" | It expired, was used, or was mistyped 5 times. Run `herdr-parrot auth code` again. |
| `429` on the page | One address approved more than 5 times or opened the page more than 30 times in 10 minutes. |
| The page could not check the app | The laptop is offline, the app's host did not answer, or too many strangers are opening the page. |
| "another herdr-parrot is running" | `serve` is already running, or must be stopped before `init --force`. |
| `405` on `GET` | Expected: Parrot keeps no sessions and offers no event stream. |
| "Herdr isn't running on the laptop." | Herdr is stopped, or uses another socket. |

Logs go to stderr; `RUST_LOG=debug` shows more. The HTTP and MCP libraries are
capped at warnings whatever `RUST_LOG` says, because below that they log
message bodies.
