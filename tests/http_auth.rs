//! The HTTP endpoint: who gets in, and what everyone else is told.

mod support;

use std::{fs, net::SocketAddr, os::unix::fs::PermissionsExt};

use herdr_parrot::{
    config::{ConfigDir, Settings},
    herdr::HerdrClient,
    http::router,
    oauth::{
        OAuth,
        access::{self, AccessClaims, ServerIdentity, SigningKey},
        cimd::ClientDocuments,
        state::StateStore,
        unix_now,
    },
};
use serde_json::json;
use support::{
    TempDir,
    fake_herdr::{FakeHerdr, Reply},
    http::{Response, initialize, post_mcp, send, tool_call},
};
use tokio::{net::TcpListener, task::JoinHandle};

const HOST: (&str, &str) = ("Host", "localhost");
const PUBLIC_URL: &str = "https://laptop.example.ts.net";
const CHALLENGE: &str = "Bearer resource_metadata=\"https://laptop.example.ts.net/.well-known/oauth-protected-resource/mcp\"";
/// Every tool the server offers.
const TOOLS: [&str; 5] = ["create", "list", "parrot_status", "rename", "switch_to"];

/// The endpoint on a free loopback port, in front of a fake Herdr.
struct Endpoint {
    addr: SocketAddr,
    oauth: OAuth,
    folder: TempDir,
    bearer: String,
    herdr: FakeHerdr,
    server: JoinHandle<()>,
}

impl Endpoint {
    async fn start() -> Self {
        let folder = TempDir::new().unwrap();
        let config = ConfigDir::new(folder.path());
        config.init(false).unwrap();
        let bearer = format!("Bearer {}", token_for(&folder, |_| {}));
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
        let oauth = OAuth::new(
            StateStore::open(folder.path()).unwrap(),
            ServerIdentity::from_public_url(&settings.public_origin().unwrap()),
            ClientDocuments::new(settings.oauth_client_hosts.clone()).unwrap(),
        );
        let app = router(oauth.clone(), &settings, HerdrClient::new(herdr.socket()))
            .unwrap()
            .into_make_service_with_connect_info::<SocketAddr>();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            addr,
            oauth,
            folder,
            bearer,
            herdr,
            server,
        }
    }

    fn signing_key(&self) -> std::path::PathBuf {
        self.folder.path().join("signing.key")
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

/// A token signed with the key in `folder`, its claims altered by `change`.
fn token_for(folder: &TempDir, change: impl FnOnce(&mut AccessClaims)) -> String {
    let key = fs::read_to_string(folder.path().join("signing.key")).unwrap();
    let key = SigningKey::from_hex(key.trim()).unwrap();
    let identity = ServerIdentity::from_public_url(PUBLIC_URL);
    let mut claims = AccessClaims::new(&identity, "https://claude.ai/client", unix_now());
    change(&mut claims);
    access::sign(&key, &claims)
}

fn assert_unauthorized(response: &Response) {
    assert_eq!(response.status, 401, "{response:?}");
    assert_eq!(response.header("www-authenticate"), Some(CHALLENGE));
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
    let altered =
        |change: fn(&mut AccessClaims)| format!("Bearer {}", token_for(&endpoint.folder, change));
    let wrong = [
        format!("Bearer {}", "0".repeat(64)),
        format!("Bearer {}", &token[..token.len() - 1]),
        format!("Bearer {token}0"),
        format!("Bearer {}", token.to_uppercase()),
        format!("Bearer {}", "a".repeat(5000)),
        altered(|claims| claims.exp = unix_now()),
        altered(|claims| claims.iat = unix_now() + 60),
        altered(|claims| claims.iss = "https://other.example".into()),
        altered(|claims| claims.aud = "https://other.example/mcp".into()),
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
async fn revoking_applies_to_the_next_request() {
    let endpoint = Endpoint::start().await;
    assert_eq!(endpoint.status_as(&endpoint.bearer).await.status, 200);
    endpoint.oauth.revoke_all().await.unwrap();

    assert_unauthorized(&endpoint.status_as(&endpoint.bearer).await);
    let new = format!("Bearer {}", token_for(&endpoint.folder, |_| {}));
    assert_eq!(endpoint.status_as(&new).await.status, 200);
}

#[tokio::test]
async fn an_emptied_or_unreadable_signing_key_refuses_everyone() {
    let endpoint = Endpoint::start().await;
    let path = endpoint.signing_key();
    let key = fs::read(&path).unwrap();
    for content in ["", "  \n", "garbage", &"0".repeat(63)] {
        fs::write(&path, content).unwrap();
        assert_unauthorized(&endpoint.status_as(&endpoint.bearer).await);
    }
    fs::write(&path, key).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    assert_unauthorized(&endpoint.status_as(&endpoint.bearer).await);
    fs::remove_file(&path).unwrap();
    assert_unauthorized(&endpoint.status_as(&endpoint.bearer).await);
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
