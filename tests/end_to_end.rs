//! The real binary, from `init` to a tool call over HTTP and the signals that
//! stop it, in front of a fake Herdr.

mod support;

use std::{
    io::{BufRead, BufReader},
    net::SocketAddr,
    os::unix::fs::PermissionsExt,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Mutex,
        mpsc::{Receiver, RecvTimeoutError, channel},
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::json;
use support::{
    fake_herdr::{FakeHerdr, Reply},
    home::{CLIENT, Home, PUBLIC_URL, finish},
    http::{Response, initialize, post_mcp, send, tool_call},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PANE_TEXT: &str = "PANE-TEXT-MUST-STAY-PRIVATE";
/// Longest wait for the server to start, log or stop.
const PATIENCE: Duration = Duration::from_secs(10);
const TUNNEL_HOST: &str = "laptop.example.ts.net";

/// `herdr-parrot serve` running on a free port.
struct Server {
    child: Child,
    /// Log lines, ending when the process does.
    lines: Receiver<String>,
    log: String,
    addr: SocketAddr,
}

impl Server {
    fn start(home: &Home, herdr: &FakeHerdr, rust_log: Option<&str>) -> Self {
        let mut command = home.command(&["serve"]);
        command
            .env("HERDR_SOCKET_PATH", herdr.socket())
            .env("HERDR_PARROT_LISTEN", "127.0.0.1:0")
            .stderr(Stdio::piped());
        if let Some(directives) = rust_log {
            command.env("RUST_LOG", directives);
        }
        let mut child = command.spawn().unwrap();
        // Read on a thread of its own: a full pipe would block the server.
        let stderr = BufReader::new(child.stderr.take().unwrap());
        let (sender, lines) = channel();
        thread::spawn(move || {
            stderr
                .lines()
                .map_while(Result::ok)
                .try_for_each(|line| sender.send(line))
        });
        let mut server = Self {
            child,
            lines,
            log: String::new(),
            addr: SocketAddr::from(([0; 4], 0)),
        };
        while server.addr.port() == 0 {
            let line = server
                .lines
                .recv_timeout(PATIENCE)
                .unwrap_or_else(|e| panic!("serve never listened ({e}): {}", server.log));
            if let Some((_, addr)) = line.split_once("listening on http://") {
                server.addr = addr.parse().unwrap();
            }
            server.log += &line;
            server.log.push('\n');
        }
        server
    }

    /// Calls the status tool the way a tunnel forwards it.
    async fn status(&self, token: &str) -> Response {
        let bearer = format!("Bearer {token}");
        let headers = [("Host", TUNNEL_HOST), ("Authorization", bearer.as_str())];
        post_mcp(self.addr, &headers, &tool_call("parrot_status"))
            .await
            .unwrap()
    }

    async fn post_form(&self, path: &str, form: &str) -> Response {
        let headers = [
            ("Host", TUNNEL_HOST),
            ("Content-Type", "application/x-www-form-urlencoded"),
        ];
        send(self.addr, "POST", path, &headers, form).await.unwrap()
    }

    /// Exchanges a refresh token.
    async fn refresh(&self, token: &str) -> Response {
        let form = format!(
            "grant_type=refresh_token&refresh_token={token}&client_id={CLIENT}\
             &resource={PUBLIC_URL}/mcp"
        );
        self.post_form("/token", &form).await
    }

    /// Posts the sign-in form for a client that is not allowed, which is
    /// refused without a request to the outside.
    async fn approve(&self, code: &str) -> Response {
        let form = format!("client_id=https://evil.example/client&code={code}");
        self.post_form("/authorize", &form).await
    }

    /// Presses Ctrl-C and returns the exit status and the whole log.
    fn interrupt(self) -> (ExitStatus, String) {
        self.signal("-INT");
        self.ended()
    }

    fn signal(&self, signal: &str) {
        let pid = self.child.id().to_string();
        assert!(
            Command::new("kill")
                .args([signal, &pid])
                .status()
                .unwrap()
                .success()
        );
    }

    /// Waits for the process to end; returns its exit status and the whole log.
    fn ended(mut self) -> (ExitStatus, String) {
        let mut log = std::mem::take(&mut self.log);
        loop {
            match self.lines.recv_timeout(PATIENCE) {
                Ok(line) => log += &(line + "\n"),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => panic!("the signal did not end serve: {log}"),
            }
        }
        (self.child.wait().unwrap(), log)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Already gone after `ended`; otherwise a failed test left it running.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn herdr() -> FakeHerdr {
    FakeHerdr::start(|request| {
        Reply::Result(match request["method"].as_str() {
            Some("ping") => json!({ "type": "pong", "version": "0.7.5", "protocol": 17 }),
            _ => json!({ "type": "agent_list", "agents": [{ "terminal_title": PANE_TEXT }] }),
        })
    })
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_connects_calls_the_tool_and_ctrl_c_ends_the_server() {
    let (home, herdr) = (Home::initialized(), herdr());
    let token = home.access_token();
    let server = Server::start(&home, &herdr, None);
    assert!(server.addr.ip().is_loopback());

    let bearer = format!("Bearer {token}");
    let headers = [("Host", TUNNEL_HOST), ("Authorization", bearer.as_str())];
    let opened = post_mcp(server.addr, &headers, &initialize())
        .await
        .unwrap();
    assert_eq!(opened.status, 200, "{opened:?}");
    assert!(opened.body.contains("herdr-parrot"), "{opened:?}");

    let response = server.status(&token).await;
    assert_eq!(
        response.tool_text(),
        "Herdr 0.7.5 is reachable on protocol 17, with 1 agent."
    );
    assert!(!response.body.contains(&token));

    let (status, log) = server.interrupt();
    assert!(status.success(), "{status}: {log}");
    // One line per request and one per tool call, with the facts to debug from.
    let request = log
        .lines()
        .find(|l| l.contains("request") && l.contains("/mcp"))
        .unwrap();
    assert!(
        request.contains("POST") && request.contains("200"),
        "{request}"
    );
    assert!(request.contains("duration_ms"), "{request}");
    let call = log.lines().find(|l| l.contains("tool call")).unwrap();
    assert!(
        call.contains("parrot_status") && call.contains("ok"),
        "{call}"
    );
    assert!(call.contains("duration_ms"), "{call}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deadline_too_short_for_create_is_warned_about() {
    let (home, herdr) = (Home::initialized(), herdr());
    for (configured, warned) in [(14, true), (15, false)] {
        let settings = format!("tool_deadline_secs = {configured}\n");
        std::fs::write(home.file("config.toml"), settings).unwrap();
        let (_, log) = Server::start(&home, &herdr, None).interrupt();
        let warning = "tool_deadline_secs is 14, but create gets 15s";
        assert_eq!(log.contains(warning), warned, "{log}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn auth_commands_reach_the_running_server() {
    let (home, herdr) = (Home::initialized(), herdr());
    home.write_refresh_token("REFRESH");
    let token = home.access_token();
    let server = Server::start(&home, &herdr, None);
    let socket = std::fs::metadata(home.file("control.sock")).unwrap();
    assert_eq!(socket.permissions().mode() & 0o777, 0o600);

    let first = code(&home);
    assert_eq!(first.len(), 9, "{first:?}");
    assert_ne!(code(&home), first);

    assert_eq!(server.status(&token).await.status, 200);
    assert!(home.run(&["auth", "revoke"]).status.success());
    assert_eq!(server.status(&token).await.status, 401);
    assert_eq!(server.refresh("REFRESH").await.status, 400);
    assert_eq!(server.status(&home.access_token()).await.status, 200);

    let (status, log) = server.interrupt();
    assert!(status.success(), "{log}");
    assert!(!home.file("control.sock").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_socket_left_by_a_killed_server_does_not_block_the_next() {
    let (home, herdr) = (Home::initialized(), herdr());
    let mut server = Server::start(&home, &herdr, None);
    server.child.kill().unwrap();
    server.child.wait().unwrap();
    assert!(home.file("control.sock").exists());
    let output = home.run(&["auth", "code"]);
    assert!(!output.status.success());
    // With no server left, revoking writes the files directly.
    assert!(home.run(&["auth", "revoke"]).status.success());

    let _server = Server::start(&home, &herdr, None);
    code(&home);
}

#[tokio::test(flavor = "multi_thread")]
async fn sigterm_ends_the_server_after_the_request_in_flight() {
    let (arrived, in_flight) = channel();
    let (release, released) = channel::<()>();
    let released = Mutex::new(released);
    let herdr = FakeHerdr::start(move |request| {
        if request["method"] == "ping" {
            arrived.send(()).unwrap();
            // Tells the runtime that this thread blocks, so that others take
            // over the tasks queued on it.
            tokio::task::block_in_place(|| {
                released.lock().unwrap().recv_timeout(PATIENCE).unwrap();
            });
            return Reply::Result(json!({ "type": "pong", "version": "0.7.5", "protocol": 17 }));
        }
        Reply::Result(json!({ "type": "agent_list", "agents": [] }))
    })
    .unwrap();
    let home = Home::initialized();
    let token = home.access_token();
    let server = Server::start(&home, &herdr, None);

    let stop_mid_request = async {
        tokio::task::block_in_place(|| in_flight.recv_timeout(PATIENCE)).unwrap();
        server.signal("-TERM");
        // Refused connections prove that the server has seen the signal.
        let sent = Instant::now();
        while tokio::net::TcpStream::connect(server.addr).await.is_ok() {
            assert!(sent.elapsed() < PATIENCE, "still accepting connections");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        release.send(()).unwrap();
    };
    let request = tokio::spawn({
        let (addr, bearer) = (server.addr, format!("Bearer {token}"));
        async move {
            let headers = [("Host", TUNNEL_HOST), ("Authorization", bearer.as_str())];
            post_mcp(addr, &headers, &tool_call("parrot_status")).await
        }
    });
    stop_mid_request.await;
    let response = request.await.unwrap().unwrap();
    assert_eq!(
        response.tool_text(),
        "Herdr 0.7.5 is reachable on protocol 17, with no agents."
    );

    let (status, log) = server.ended();
    assert!(status.success(), "{status}: {log}");
    assert!(!home.file("control.sock").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn text_from_strangers_is_cut_in_the_log() {
    let (home, herdr) = (Home::initialized(), herdr());
    let server = Server::start(&home, &herdr, None);
    let longest = format!("/{}", "a".repeat(199));
    let too_long = format!("/{}", "b".repeat(5000));
    // The two places that log a path: behind the host check, and in it.
    for host in [TUNNEL_HOST, "evil.example"] {
        for path in [&longest, &too_long] {
            send(server.addr, "GET", path, &[("Host", host)], "")
                .await
                .unwrap();
        }
    }
    let (long_host, long_method) = ("h".repeat(300_000), "M".repeat(300_000));
    let not_utf8 = vec![0xff; 300_000];
    let requests: [&[&[u8]]; 4] = [
        &[b"GET / HTTP/1.1\r\nHost: ", long_host.as_bytes()],
        &[b"GET / HTTP/1.1\r\nHost: ", &not_utf8],
        // The method is logged behind the host check and in it.
        &[long_method.as_bytes(), b" / HTTP/1.1\r\nHost: localhost"],
        &[long_method.as_bytes(), b" / HTTP/1.1\r\nHost: evil.example"],
    ];
    for request in requests {
        let mut stream = tokio::net::TcpStream::connect(server.addr).await.unwrap();
        stream.write_all(&request.concat()).await.unwrap();
        let end = b"\r\nConnection: close\r\n\r\n";
        stream.write_all(end).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        assert!(answer.starts_with("HTTP/1.1 4"), "{answer}");
    }
    let (_, log) = server.interrupt();
    for (text, count) in [
        ("h".repeat(200), 1),
        ("\\xff".repeat(50), 1),
        ("M".repeat(200), 2),
    ] {
        assert_eq!(log.matches(&format!("\"{text}...[cut]\"")).count(), count);
    }
    let longest_line = log.lines().map(str::len).max().unwrap();
    assert!(longest_line < 1000, "{longest_line}");
    let whole = |line: &&str| line.contains(&longest) && !line.contains("[cut]");
    let cut = format!("/{}...[cut]", "b".repeat(199));
    assert_eq!(log.lines().filter(whole).count(), 2, "{log}");
    assert_eq!(log.matches(&cut).count(), 2, "{log}");
    assert!(!log.contains(&"b".repeat(200)), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_client_cannot_hold_up_a_stop() {
    let (home, herdr) = (Home::initialized(), herdr());
    let server = Server::start(&home, &herdr, None);
    let mut stalled = tokio::net::TcpStream::connect(server.addr).await.unwrap();
    stalled.write_all(b"GET /mcp HTTP/1.1\r\nHo").await.unwrap();
    // A request answered after it shows that the server has taken it on.
    send(server.addr, "GET", "/", &[("Host", TUNNEL_HOST)], "")
        .await
        .unwrap();

    let sent = Instant::now();
    server.signal("-TERM");
    let (status, log) = server.ended();
    assert!(status.success(), "{status}: {log}");
    assert!(sent.elapsed() < Duration::from_secs(8), "{log}");
    assert!(!home.file("control.sock").exists());
}

#[test]
fn a_log_file_replaces_stderr_and_shows_why_serve_stopped() {
    let home = Home::initialized();
    let path = home.path().join("p.log");
    let mut command = home.command(&["serve", "--log-file"]);
    command
        .arg(&path)
        .env("HERDR_PARROT_TOOL_DEADLINE_SECS", "0");
    assert!(!finish(&mut command).status.success());
    let log = std::fs::read_to_string(&path).unwrap();
    assert!(
        log.contains("tool_deadline_secs must be at least 1"),
        "{log}"
    );

    let mut command = home.command(&["serve", "--log-file", "/missing/p.log"]);
    let output = finish(&mut command);
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("cannot write the log file"), "{stderr}");
}

/// What `auth code` prints.
fn code(home: &Home) -> String {
    let output = home.run(&["auth", "code"]);
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn no_log_level_reveals_secrets_or_message_bodies() {
    let herdr = herdr();
    for directives in [
        "trace",
        // Parrot's own target is named because per-module directives alone
        // silence everything else, and the test needs to see that it logged.
        "rmcp::transport=trace,hyper::proto=trace,herdr_parrot=trace",
        "trace,rmcp=trace,hyper=trace,hyper_util=trace,axum=trace,tower=trace,tower_http=trace,\
         reqwest=trace,rustls=trace,hyper_rustls=trace",
    ] {
        let home = Home::initialized();
        home.write_refresh_token("OLD-REFRESH-TOKEN");
        let server = Server::start(&home, &herdr, Some(directives));
        let sign_in_code = code(&home);
        let refused = server.approve(&sign_in_code).await;
        assert_eq!(refused.status, 400, "{refused:?}");
        let issued = server.refresh("OLD-REFRESH-TOKEN").await;
        assert_eq!(issued.status, 200, "{issued:?}");
        let issued: serde_json::Value = serde_json::from_str(&issued.body).unwrap();
        let access = issued["access_token"].as_str().unwrap();
        let refresh = issued["refresh_token"].as_str().unwrap();
        assert_eq!(server.status(access).await.status, 200);
        assert_eq!(server.status("WRONG-TOKEN").await.status, 401);
        let (_, log) = server.interrupt();

        assert!(
            log.contains("tool call") && log.contains("issued") && log.contains("refused"),
            "nothing was logged with {directives}: {log}"
        );
        for secret in [
            access,
            refresh,
            "OLD-REFRESH-TOKEN",
            &sign_in_code,
            home.read("signing.key").trim(),
            "WRONG-TOKEN",
            PANE_TEXT,
            "is reachable on protocol",
            "jsonrpc",
        ] {
            assert!(
                !log.contains(secret),
                "{secret} in the log with {directives}: {log}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn status_answers_in_under_a_second_at_p95() {
    let (home, herdr) = (Home::initialized(), herdr());
    let token = home.access_token();
    let server = Server::start(&home, &herdr, None);

    let mut times = Vec::new();
    for _ in 0..40 {
        let started = Instant::now();
        assert_eq!(server.status(&token).await.status, 200);
        times.push(started.elapsed());
    }
    times.sort();
    let p95 = times[times.len() * 95 / 100 - 1];
    assert!(p95 < Duration::from_secs(1), "p95 was {p95:?}");
}
