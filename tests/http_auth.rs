//! The HTTP endpoint: who gets in, and what everyone else is told.

mod support;

use std::{fs, net::SocketAddr, os::unix::fs::PermissionsExt};

use herdr_parrot::{
    config::{ConfigDir, Settings},
    herdr::HerdrClient,
    http::router,
};
use serde_json::json;
use support::{
    TempDir,
    fake_herdr::{FakeHerdr, Reply},
    http::{Response, initialize, post_mcp, send, tool_call},
};
use tokio::{net::TcpListener, task::JoinHandle};

const HOST: (&str, &str) = ("Host", "localhost");
/// Every tool the server offers.
const TOOLS: [&str; 1] = ["parrot_status"];

/// The endpoint on a free loopback port, in front of a fake Herdr.
struct Endpoint {
    addr: SocketAddr,
    config: ConfigDir,
    folder: TempDir,
    bearer: String,
    herdr: FakeHerdr,
    server: JoinHandle<()>,
}

impl Endpoint {
    async fn start() -> Self {
        let folder = TempDir::new().unwrap();
        let config = ConfigDir::new(folder.path());
        let bearer = format!("Bearer {}", config.init().unwrap().reveal());
        let herdr = FakeHerdr::start(|request| {
            Reply::Result(match request["method"].as_str() {
                Some("ping") => json!({ "version": "0.7.5", "protocol": 17 }),
                _ => json!({ "agents": [{}, {}] }),
            })
        })
        .unwrap();
        let settings = Settings {
            public_url: Some("https://Laptop.example.ts.net".into()),
            allowed_hosts: vec!["parrot.example.com".into()],
            ..Settings::default()
        };
        let app = router(config.clone(), &settings, HerdrClient::new(herdr.socket())).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            addr,
            config,
            folder,
            bearer,
            herdr,
            server,
        }
    }

    fn credentials(&self) -> std::path::PathBuf {
        self.folder.path().join("credentials")
    }

    async fn status(&self, headers: &[(&str, &str)]) -> Response {
        post_mcp(self.addr, headers, &tool_call("parrot_status"))
            .await
            .unwrap()
    }

    /// Calls the status tool with a good host and this `Authorization`.
    async fn status_as(&self, authorization: &str) -> Response {
        self.status(&[HOST, ("Authorization", authorization)]).await
    }

    fn assert_herdr_untouched(&self) {
        assert_eq!(self.herdr.methods(), [""; 0]);
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn assert_unauthorized(response: &Response) {
    assert_eq!(response.status, 401, "{response:?}");
    assert_eq!(response.header("www-authenticate"), Some("Bearer"));
    assert_eq!(response.body, "unauthorized");
}

// Authentication

#[tokio::test]
async fn right_token_reaches_herdr() {
    let endpoint = Endpoint::start().await;
    let response = endpoint.status_as(&endpoint.bearer).await;

    assert_eq!(response.status, 200, "{response:?}");
    assert_eq!(
        response.tool_text(),
        "Herdr 0.7.5 is reachable on protocol 17, with 2 agents."
    );
    assert_eq!(endpoint.herdr.methods(), ["ping", "agent.list"]);
}

#[tokio::test]
async fn every_tool_is_refused_without_the_right_token() {
    let endpoint = Endpoint::start().await;
    let token = endpoint.bearer.strip_prefix("Bearer ").unwrap();
    let malformed = [
        token.to_owned(),
        format!("Basic {token}"),
        format!("Bearer{token}"),
        "Bearer".to_owned(),
        "Bearer ".to_owned(),
        String::new(),
    ];
    let wrong = [
        format!("Bearer {}", "0".repeat(64)),
        format!("Bearer {}", &token[..63]),
        format!("Bearer {token}0"),
        format!("Bearer {}", token.to_uppercase()),
    ];

    for tool in TOOLS {
        let message = tool_call(tool);
        assert_unauthorized(&post_mcp(endpoint.addr, &[HOST], &message).await.unwrap());
        for value in malformed.iter().chain(&wrong) {
            let headers = [HOST, ("Authorization", value.as_str())];
            assert_unauthorized(&post_mcp(endpoint.addr, &headers, &message).await.unwrap());
        }
        // Two credentials are ambiguous, even when one of them is right.
        let headers = [
            HOST,
            ("Authorization", &endpoint.bearer),
            ("Authorization", "Bearer other"),
        ];
        assert_unauthorized(&post_mcp(endpoint.addr, &headers, &message).await.unwrap());
    }
    endpoint.assert_herdr_untouched();
}

#[tokio::test]
async fn the_tool_list_under_test_is_complete() {
    let endpoint = Endpoint::start().await;
    let message = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let headers = [HOST, ("Authorization", endpoint.bearer.as_str())];
    let response = post_mcp(endpoint.addr, &headers, &message).await.unwrap();

    let body: serde_json::Value = serde_json::from_str(&response.body).unwrap();
    let names: Vec<_> = body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].clone())
        .collect();
    assert_eq!(names, TOOLS);
}

#[tokio::test]
async fn a_rotated_token_applies_to_the_next_request() {
    let endpoint = Endpoint::start().await;
    let rotated = format!(
        "Bearer {}",
        endpoint.config.rotate_token().unwrap().reveal()
    );

    assert_unauthorized(&endpoint.status_as(&endpoint.bearer).await);
    assert_eq!(endpoint.status_as(&rotated).await.status, 200);
}

#[tokio::test]
async fn emptied_or_unreadable_credentials_refuse_everyone() {
    let endpoint = Endpoint::start().await;
    let path = endpoint.credentials();
    let refuse_everyone = async |case: &str| {
        for value in [endpoint.bearer.as_str(), "Bearer ", "Bearer", "Bearer  "] {
            let response = endpoint.status_as(value).await;
            assert_eq!(response.status, 401, "{case}, {value:?}: {response:?}");
        }
    };

    for content in ["", "token = \"\"\n", "token = \"  \"\n", "garbage"] {
        fs::write(&path, content).unwrap();
        refuse_everyone(content).await;
    }
    endpoint.config.rotate_token().unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    refuse_everyone("unreadable").await;
    fs::remove_file(&path).unwrap();
    refuse_everyone("missing").await;
    endpoint.assert_herdr_untouched();
}

// Stateless transport

#[tokio::test]
async fn get_and_delete_are_not_allowed() {
    let endpoint = Endpoint::start().await;
    let headers = [
        HOST,
        ("Authorization", endpoint.bearer.as_str()),
        ("Accept", "text/event-stream"),
    ];
    for method in ["GET", "DELETE"] {
        let response = send(endpoint.addr, method, "/mcp", &headers, "")
            .await
            .unwrap();
        assert_eq!(response.status, 405, "{method}: {response:?}");
        assert_eq!(response.header("allow"), Some("POST"));
        assert_eq!(response.header("mcp-session-id"), None);

        assert_unauthorized(
            &send(endpoint.addr, method, "/mcp", &[HOST], "")
                .await
                .unwrap(),
        );
    }
}

#[tokio::test]
async fn no_session_is_created_and_none_is_needed() {
    let endpoint = Endpoint::start().await;
    let headers = [HOST, ("Authorization", endpoint.bearer.as_str())];
    let opened = post_mcp(endpoint.addr, &headers, &initialize())
        .await
        .unwrap();
    // No initialize on this connection: each request stands on its own.
    let called = endpoint.status(&headers).await;

    for response in [opened, called] {
        assert_eq!(response.status, 200, "{response:?}");
        assert_eq!(response.header("content-type"), Some("application/json"));
        assert_eq!(response.header("mcp-session-id"), None);
    }
}

// Host and Origin

#[tokio::test]
async fn unknown_host_is_misdirected_on_every_path_before_authentication() {
    let endpoint = Endpoint::start().await;
    for host in [
        "evil.example",
        "evil.example:8787",
        "localhost.evil.example",
        "127.0.0.1.evil.example",
        "localhost@evil.example",
        "",
    ] {
        for path in ["/mcp", "/", "/other"] {
            for authorization in [endpoint.bearer.as_str(), "Bearer wrong"] {
                let headers = [("Host", host), ("Authorization", authorization)];
                let response = send(endpoint.addr, "POST", path, &headers, "{}")
                    .await
                    .unwrap();
                assert_eq!(response.status, 421, "{host:?} {path}: {response:?}");
            }
        }
    }
    endpoint.assert_herdr_untouched();
}

#[tokio::test]
async fn conflicting_hosts_are_misdirected() {
    let endpoint = Endpoint::start().await;
    let auth = ("Authorization", endpoint.bearer.as_str());
    let two = [HOST, ("Host", "evil.example"), auth];
    assert_eq!(endpoint.status(&two).await.status, 421);

    // An absolute request target names a host of its own.
    let response = send(
        endpoint.addr,
        "POST",
        "http://evil.example/mcp",
        &[HOST, auth],
        "",
    )
    .await
    .unwrap();
    assert_eq!(response.status, 421, "{response:?}");
}

#[tokio::test]
async fn loopback_and_configured_hosts_pass() {
    let endpoint = Endpoint::start().await;
    for host in [
        "127.0.0.1:8787",
        "[::1]:8787",
        "localhost:8787",
        "127.0.0.1",
        "[::1]",
        "LOCALHOST",
        "laptop.example.ts.net",
        "laptop.example.ts.net:443",
        "parrot.example.com",
    ] {
        let headers = [("Host", host), ("Authorization", endpoint.bearer.as_str())];
        let response = endpoint.status(&headers).await;
        assert_eq!(response.status, 200, "{host}: {response:?}");
    }
}

#[tokio::test]
async fn foreign_or_null_origin_is_forbidden_before_authentication() {
    let endpoint = Endpoint::start().await;
    for origin in [
        "https://evil.example",
        "null",
        "https://localhost@evil.example",
        "https://localhost.evil.example",
        "laptop.example.ts.net",
        "",
    ] {
        for authorization in [endpoint.bearer.as_str(), "Bearer wrong"] {
            let headers = [HOST, ("Origin", origin), ("Authorization", authorization)];
            let response = endpoint.status(&headers).await;
            assert_eq!(response.status, 403, "{origin:?}: {response:?}");
        }
        let response = send(
            endpoint.addr,
            "GET",
            "/other",
            &[HOST, ("Origin", origin)],
            "",
        )
        .await
        .unwrap();
        assert_eq!(response.status, 403, "{origin:?}: {response:?}");
    }
    endpoint.assert_herdr_untouched();

    for origin in [
        "https://laptop.example.ts.net",
        "http://localhost:3000",
        "http://[::1]:1",
    ] {
        let headers = [
            HOST,
            ("Origin", origin),
            ("Authorization", endpoint.bearer.as_str()),
        ];
        assert_eq!(endpoint.status(&headers).await.status, 200, "{origin}");
    }
}

#[tokio::test]
async fn other_paths_are_not_found() {
    let endpoint = Endpoint::start().await;
    for path in ["/", "/other", "/mcp/", "/mcp/x"] {
        let response = send(endpoint.addr, "GET", path, &[HOST], "").await.unwrap();
        assert_eq!(response.status, 404, "{path}: {response:?}");
    }
}
