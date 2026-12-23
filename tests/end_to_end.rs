//! The real binary, from `init` to a tool call over HTTP and Ctrl-C, in front
//! of a fake Herdr.

mod support;

use std::{
    io::{BufRead, BufReader},
    net::SocketAddr,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc::{Receiver, RecvTimeoutError, channel},
    thread,
    time::{Duration, Instant},
};

use serde_json::json;
use support::{
    fake_herdr::{FakeHerdr, Reply},
    home::{Home, token_in},
    http::{Response, initialize, post_mcp, tool_call},
};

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
            .env("HERDR_PARROT_PUBLIC_URL", format!("https://{TUNNEL_HOST}"))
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

    /// Presses Ctrl-C and returns the exit status and the whole log.
    fn interrupt(mut self) -> (ExitStatus, String) {
        let pid = self.child.id().to_string();
        assert!(
            Command::new("kill")
                .args(["-INT", &pid])
                .status()
                .unwrap()
                .success()
        );
        let mut log = std::mem::take(&mut self.log);
        loop {
            match self.lines.recv_timeout(PATIENCE) {
                Ok(line) => log += &(line + "\n"),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => panic!("Ctrl-C did not end serve: {log}"),
            }
        }
        (self.child.wait().unwrap(), log)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Already gone after `interrupt`; otherwise a failed test left it running.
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
    let token = token_in(&home.credentials());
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
async fn rotating_the_token_locks_out_the_old_one_without_a_restart() {
    let (home, herdr) = (Home::initialized(), herdr());
    let old = token_in(&home.credentials());
    let server = Server::start(&home, &herdr, None);
    assert_eq!(server.status(&old).await.status, 200);

    assert!(home.run(&["rotate-token"]).status.success());

    assert_eq!(server.status(&old).await.status, 401);
    assert_eq!(
        server.status(&token_in(&home.credentials())).await.status,
        200
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn no_log_level_reveals_the_token_or_message_bodies() {
    let (home, herdr) = (Home::initialized(), herdr());
    let token = token_in(&home.credentials());
    for directives in [
        "trace",
        // Parrot's own target is named because per-module directives alone
        // silence everything else, and the test needs to see that it logged.
        "rmcp::transport=trace,hyper::proto=trace,herdr_parrot=trace",
        "trace,rmcp=trace,hyper=trace,hyper_util=trace,axum=trace,tower=trace,tower_http=trace",
    ] {
        let server = Server::start(&home, &herdr, Some(directives));
        assert_eq!(server.status(&token).await.status, 200);
        assert_eq!(server.status("WRONG-TOKEN").await.status, 401);
        let (_, log) = server.interrupt();

        assert!(
            log.contains("tool call"),
            "nothing was logged with {directives}: {log}"
        );
        for secret in [
            &token,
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
    let token = token_in(&home.credentials());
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
