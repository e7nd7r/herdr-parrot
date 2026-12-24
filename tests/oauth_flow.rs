//! Sign-in end to end against the in-process app: discovery, the page, the
//! code from the control socket, tokens, a tool call and revocation. Client
//! documents come from a local stub.

mod support;

use std::{
    io::Write,
    net::SocketAddr,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use axum::{Json, Router, routing::get};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use herdr_parrot::{
    config::{ConfigDir, Settings},
    control::{self, Command, ControlSocket},
    herdr::HerdrClient,
    http::router,
    logging,
    oauth::{OAuth, access::ServerIdentity, cimd::ClientDocuments, state::StateStore},
};
use reqwest::Url;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use support::{
    TempDir,
    fake_herdr::{FakeHerdr, Reply},
    http::{Response, post_mcp, send, tool_call},
};
use tokio::{
    net::TcpListener,
    task::{JoinHandle, JoinSet},
};

const PUBLIC_URL: &str = "https://laptop.example.ts.net";
const RESOURCE: &str = "https://laptop.example.ts.net/mcp";
const HOST: (&str, &str) = ("Host", "laptop.example.ts.net");
const HOSTED: &str = "https://claude.ai/api/mcp/auth_callback";
const LOOPBACK: &str = "http://localhost:49152/callback";
const VERIFIER: &str = "verifier-0123456789-0123456789-0123456789-abc";
const FORM: (&str, &str) = ("Content-Type", "application/x-www-form-urlencoded");
const WRONG: &str = "AAAA-AAAA";

type Params = Vec<(&'static str, String)>;

/// Everything logged by this test process at the most verbose level.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

fn log() -> &'static Log {
    static LOG: OnceLock<Log> = OnceLock::new();
    LOG.get_or_init(|| {
        let log = Log::default();
        let writer = log.clone();
        let subscriber = logging::subscriber("trace", move || writer.clone());
        tracing::subscriber::set_global_default(subscriber).unwrap();
        log
    })
}

struct App {
    addr: SocketAddr,
    folder: TempDir,
    stub: SocketAddr,
    fetches: Arc<AtomicUsize>,
    herdr: FakeHerdr,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for App {
    fn drop(&mut self) {
        self.tasks.iter().for_each(JoinHandle::abort);
    }
}

impl App {
    async fn start() -> Self {
        log();
        let folder = TempDir::new().unwrap();
        let config = ConfigDir::new(folder.path());
        config.init(false).unwrap();
        let herdr = FakeHerdr::start(|request| {
            Reply::Result(match request["method"].as_str() {
                Some("ping") => json!({ "version": "0.7.5", "protocol": 17 }),
                _ => json!({ "agents": [{}, {}] }),
            })
        })
        .unwrap();
        let settings = Settings {
            public_url: Some(PUBLIC_URL.into()),
            ..Settings::default()
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stub = listener.local_addr().unwrap();
        let fetches = Arc::new(AtomicUsize::new(0));
        let document = |name: &'static str, redirects: &'static [&'static str]| {
            let fetches = Arc::clone(&fetches);
            get(move || async move {
                fetches.fetch_add(1, Ordering::SeqCst);
                Json(json!({
                    "client_id": format!("https://claude.ai:{}/{name}", stub.port()),
                    "client_name": format!("Client <{name}>"),
                    "redirect_uris": redirects,
                }))
            })
        };
        let documents = Router::new()
            .route("/app", document("app", &[HOSTED]))
            .route("/code", document("code", &["http://localhost/callback"]))
            .route(
                "/evil",
                document("evil", &["https://evil.example/callback"]),
            );

        let oauth = OAuth::new(
            StateStore::open(folder.path()).unwrap(),
            ServerIdentity::from_public_url(PUBLIC_URL),
            ClientDocuments::over_plain_http_for_tests(settings.oauth_client_hosts.clone(), stub)
                .unwrap(),
        );
        let control = ControlSocket::bind(folder.path()).unwrap();
        let app = router(oauth.clone(), &settings, HerdrClient::new(herdr.socket())).unwrap();
        let app_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = app_listener.local_addr().unwrap();
        let app = app.into_make_service_with_connect_info::<SocketAddr>();
        let tasks = vec![
            tokio::spawn(async move { axum::serve(listener, documents).await.unwrap() }),
            tokio::spawn(control.run(oauth)),
            tokio::spawn(async move { axum::serve(app_listener, app).await.unwrap() }),
        ];
        Self {
            addr,
            folder,
            stub,
            fetches,
            herdr,
            tasks,
        }
    }

    fn client(&self, name: &str) -> String {
        format!("https://claude.ai:{}/{name}", self.stub.port())
    }

    fn authorize_params(&self, client: &str, redirect_uri: &str) -> Params {
        vec![
            ("response_type", "code".into()),
            ("client_id", self.client(client)),
            ("redirect_uri", redirect_uri.into()),
            ("state", "opaque state&value".into()),
            ("code_challenge", challenge()),
            ("code_challenge_method", "S256".into()),
            ("resource", RESOURCE.into()),
        ]
    }

    async fn get(&self, target: &str) -> Response {
        send(self.addr, "GET", target, &[HOST], "").await.unwrap()
    }

    async fn show_page(&self, params: &Params) -> Response {
        self.get(&format!("/authorize?{}", encode(params))).await
    }

    /// Posts the page's form as a browser at `ip` behind the tunnel does.
    async fn approve_from(&self, ip: &str, params: &Params, code: &str) -> Response {
        let mut params = params.clone();
        params.push(("code", code.into()));
        let headers = [HOST, FORM, ("Origin", PUBLIC_URL), ("X-Forwarded-For", ip)];
        send(self.addr, "POST", "/authorize", &headers, &encode(&params))
            .await
            .unwrap()
    }

    async fn approve(&self, params: &Params, code: &str) -> Response {
        self.approve_from("203.0.113.1", params, code).await
    }

    /// What `herdr-parrot auth code` prints.
    async fn sign_in_code(&self) -> String {
        control::request(self.folder.path(), Command::SignInCode)
            .await
            .unwrap()
    }

    async fn token(&self, params: &Params) -> Response {
        send(self.addr, "POST", "/token", &[HOST, FORM], &encode(params))
            .await
            .unwrap()
    }

    async fn status(&self, access_token: &str) -> Response {
        let bearer = format!("Bearer {access_token}");
        let headers = [HOST, ("Authorization", bearer.as_str())];
        post_mcp(self.addr, &headers, &tool_call("parrot_status"))
            .await
            .unwrap()
    }

    fn code_grant(&self, client: &str, redirect_uri: &str, code: &str) -> Params {
        vec![
            ("grant_type", "authorization_code".into()),
            ("code", code.into()),
            ("client_id", self.client(client)),
            ("redirect_uri", redirect_uri.into()),
            ("resource", RESOURCE.into()),
            ("code_verifier", VERIFIER.into()),
        ]
    }

    fn refresh_grant(&self, client: &str, refresh_token: &str) -> Params {
        vec![
            ("grant_type", "refresh_token".into()),
            ("refresh_token", refresh_token.into()),
            ("client_id", self.client(client)),
            ("resource", RESOURCE.into()),
        ]
    }
}

fn challenge() -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER))
}

fn encode(params: &Params) -> String {
    let url = Url::parse_with_params("http://x/", params).unwrap();
    url.query().unwrap().to_owned()
}

fn with(params: &Params, name: &str, value: &str) -> Params {
    let mut params = params.clone();
    let param = params.iter_mut().find(|(n, _)| *n == name).unwrap();
    param.1 = value.into();
    params
}

fn without(params: &Params, name: &str) -> Params {
    let mut params = params.clone();
    params.retain(|(n, _)| *n != name);
    params
}

fn body(response: &Response) -> Value {
    serde_json::from_str(&response.body).unwrap_or_else(|e| panic!("{e}: {response:?}"))
}

/// The redirect's target without its query, and one lookup into that query.
fn redirect(response: &Response) -> (String, impl Fn(&str) -> Option<String> + use<>) {
    assert_eq!(response.status, 302, "{response:?}");
    let url = Url::parse(response.header("location").unwrap()).unwrap();
    let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    let target = url.as_str().split('?').next().unwrap().to_owned();
    let find = move |name: &str| {
        let mut values = pairs.iter().filter(|(n, _)| n == name);
        let value = values.next().map(|(_, v)| v.clone());
        assert!(values.next().is_none(), "{name} repeated");
        value
    };
    (target, find)
}

fn assert_approved(response: &Response) {
    let (_, query) = redirect(response);
    assert!(query("code").is_some(), "{response:?}");
}

fn assert_page(response: &Response, status: u16) {
    assert_eq!(response.status, status, "{response:?}");
    assert_eq!(response.header("location"), None);
    for (name, value) in [
        ("content-type", "text/html; charset=utf-8"),
        ("content-security-policy", "frame-ancestors 'none'"),
        ("x-frame-options", "DENY"),
        ("cache-control", "no-store"),
    ] {
        assert_eq!(response.header(name), Some(value), "{name}");
    }
}

fn assert_token_error(response: &Response, error: &str) {
    assert_eq!(response.status, 400, "{response:?}");
    assert_eq!(response.header("cache-control"), Some("no-store"));
    // Nothing else: the body must not say which check failed.
    assert_eq!(body(response), json!({ "error": error }));
}

/// Follows a client from the bare MCP URL to a revoked session.
async fn whole_flow(client: &str, redirect_uri: &str) {
    let app = App::start().await;

    // The client knows only `<public_url>/mcp`.
    let refused = post_mcp(app.addr, &[HOST], &tool_call("parrot_status"))
        .await
        .unwrap();
    assert_eq!(refused.status, 401);
    let challenge = refused.header("www-authenticate").unwrap();
    let metadata_url = challenge
        .strip_prefix("Bearer resource_metadata=\"")
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap();
    let path = metadata_url.strip_prefix(PUBLIC_URL).unwrap();
    let resource = body(&app.get(path).await);
    assert_eq!(resource["resource"], RESOURCE);
    assert_eq!(resource["authorization_servers"], json!([PUBLIC_URL]));
    let server = body(&app.get("/.well-known/oauth-authorization-server").await);
    assert_eq!(
        server["authorization_endpoint"],
        format!("{PUBLIC_URL}/authorize")
    );
    assert_eq!(server["token_endpoint"], format!("{PUBLIC_URL}/token"));

    // The user opens the page, then types the code from the terminal.
    let params = app.authorize_params(client, redirect_uri);
    assert_page(&app.show_page(&params).await, 200);
    let sign_in_code = app.sign_in_code().await;
    let (target, query) = redirect(&app.approve(&params, &sign_in_code).await);
    assert_eq!(target, redirect_uri);
    assert_eq!(query("state").as_deref(), Some("opaque state&value"));
    assert_eq!(query("iss").as_deref(), Some(PUBLIC_URL));
    let code = query("code").unwrap();

    let issued = app
        .token(&app.code_grant(client, redirect_uri, &code))
        .await;
    assert_eq!(issued.status, 200, "{issued:?}");
    assert_eq!(issued.header("cache-control"), Some("no-store"));
    let issued = body(&issued);
    assert_eq!(issued["token_type"], "Bearer");
    assert_eq!(issued["expires_in"], 3600);
    let access = issued["access_token"].as_str().unwrap();
    let status = app.status(access).await;
    assert_eq!(status.status, 200, "{status:?}");
    assert_eq!(
        status.tool_text(),
        "Herdr 0.7.5 is reachable on protocol 17, with 2 agents."
    );

    let refresh = issued["refresh_token"].as_str().unwrap();
    let renewed = body(&app.token(&app.refresh_grant(client, refresh)).await);
    let new_access = renewed["access_token"].as_str().unwrap();
    let new_refresh = renewed["refresh_token"].as_str().unwrap();
    assert_eq!(app.status(new_access).await.status, 200);

    let calls = app.herdr.methods().len();
    control::request(app.folder.path(), Command::Revoke)
        .await
        .unwrap();
    for token in [access, new_access] {
        assert_eq!(app.status(token).await.status, 401);
    }
    assert_eq!(app.herdr.methods().len(), calls);
    let after = app.token(&app.refresh_grant(client, new_refresh)).await;
    assert_token_error(&after, "invalid_grant");

    let log = log().text();
    assert!(
        log.contains("client document") && log.contains("issued"),
        "{log}"
    );
    let typed = sign_in_code.replace('-', "");
    for secret in [
        &sign_in_code,
        &typed,
        &code,
        access,
        refresh,
        new_access,
        new_refresh,
        VERIFIER,
        "Client <",
        "redirect_uris",
    ] {
        assert!(!log.contains(secret), "{secret} was logged");
    }
}

#[tokio::test]
async fn the_claude_app_signs_in_and_calls_parrot_status() {
    whole_flow("app", HOSTED).await;
}

#[tokio::test]
async fn claude_code_signs_in_through_loopback_on_any_port_and_calls_parrot_status() {
    whole_flow("code", LOOPBACK).await;
}

// Discovery

#[tokio::test]
async fn metadata_comes_from_public_url_whatever_the_host() {
    let app = App::start().await;
    let resource = json!({
        "resource": RESOURCE,
        "authorization_servers": [PUBLIC_URL],
        "bearer_methods_supported": ["header"],
    });
    let server = json!({
        "issuer": PUBLIC_URL,
        "authorization_endpoint": format!("{PUBLIC_URL}/authorize"),
        "token_endpoint": format!("{PUBLIC_URL}/token"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "client_id_metadata_document_supported": true,
        "authorization_response_iss_parameter_supported": true,
    });
    for (path, expected) in [
        ("/.well-known/oauth-protected-resource/mcp", &resource),
        ("/.well-known/oauth-protected-resource", &resource),
        ("/.well-known/oauth-authorization-server", &server),
    ] {
        for host in ["laptop.example.ts.net", "localhost:8787", "127.0.0.1"] {
            let response = send(app.addr, "GET", path, &[("Host", host)], "")
                .await
                .unwrap();
            assert_eq!(response.status, 200, "{path} {host}");
            assert_eq!(&body(&response), expected, "{path} {host}");
        }
        let post = send(app.addr, "POST", path, &[HOST], "").await.unwrap();
        assert_eq!(post.status, 405);
        let foreign = send(app.addr, "GET", path, &[("Host", "evil.example")], "")
            .await
            .unwrap();
        assert_eq!(foreign.status, 421);
    }
}

// The sign-in page

#[tokio::test]
async fn the_page_names_the_client_and_where_the_result_goes() {
    let app = App::start().await;
    let warning = "Any program on this computer can listen on that port";
    let hosted = app.show_page(&app.authorize_params("app", HOSTED)).await;
    assert_page(&hosted, 200);
    assert!(
        hosted
            .body
            .contains("<bdi>Client &lt;app&gt;</bdi> (claude.ai) wants access")
    );
    assert!(hosted.body.contains("goes to <strong>claude.ai</strong>"));
    assert!(!hosted.body.contains(warning));
    let loopback = app.show_page(&app.authorize_params("code", LOOPBACK)).await;
    assert!(
        loopback
            .body
            .contains("goes to <strong>localhost:49152</strong>")
    );
    assert!(loopback.body.contains(warning));
}

#[tokio::test]
async fn unknown_clients_and_redirects_get_an_error_page_and_no_redirect() {
    let app = App::start().await;
    let good = app.authorize_params("app", HOSTED);
    let mut repeated = good.clone();
    repeated.push(("redirect_uri", HOSTED.into()));
    let mut cases = vec![
        with(&good, "client_id", "https://evil.example/client"),
        with(&good, "client_id", "not a url"),
        with(&good, "client_id", &app.client("missing")),
        without(&good, "client_id"),
        with(&good, "redirect_uri", "https://claude.ai/other"),
        with(&good, "redirect_uri", LOOPBACK),
        without(&good, "redirect_uri"),
        repeated,
        // Listed by the client, but not a place Parrot sends codes to.
        app.authorize_params("evil", "https://evil.example/callback"),
    ];
    for uri in [
        "http://evil.example/callback",
        "http://10.0.0.1:49152/callback",
        "https://evil/127.0.0.1/callback",
    ] {
        cases.push(app.authorize_params("code", uri));
    }
    let code = app.sign_in_code().await;
    for (n, params) in cases.iter().enumerate() {
        assert_page(&app.show_page(params).await, 400);
        // Not even with a valid code.
        let ip = format!("203.0.113.{n}");
        assert_page(&app.approve_from(&ip, params, &code).await, 400);
    }
    // None of them used up the code.
    assert_approved(&app.approve_from("198.51.100.1", &good, &code).await);
}

#[tokio::test]
async fn a_client_outside_the_allowlist_is_never_fetched() {
    let app = App::start().await;
    let evil = format!("https://evil.example:{}/app", app.stub.port());
    let params = with(&app.authorize_params("app", HOSTED), "client_id", &evil);
    assert_page(&app.show_page(&params).await, 400);
    assert_eq!(app.fetches.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn other_errors_redirect_with_error_state_and_iss_even_on_post() {
    let app = App::start().await;
    let good = app.authorize_params("code", LOOPBACK);
    let mut repeated = good.clone();
    repeated.push(("code_challenge", challenge()));
    let code = app.sign_in_code().await;
    for (n, (params, error)) in [
        (
            with(&good, "response_type", "token"),
            "unsupported_response_type",
        ),
        (without(&good, "response_type"), "invalid_request"),
        (
            with(&good, "code_challenge_method", "plain"),
            "invalid_request",
        ),
        (without(&good, "code_challenge_method"), "invalid_request"),
        (
            with(&good, "code_challenge", &"a".repeat(42)),
            "invalid_request",
        ),
        (
            with(&good, "code_challenge", &"a".repeat(44)),
            "invalid_request",
        ),
        (
            with(&good, "code_challenge", &"+".repeat(43)),
            "invalid_request",
        ),
        (without(&good, "code_challenge"), "invalid_request"),
        (repeated, "invalid_request"),
        (
            with(&good, "resource", "https://other.example/mcp"),
            "invalid_request",
        ),
        (without(&good, "resource"), "invalid_request"),
    ]
    .into_iter()
    .enumerate()
    {
        // The POST carries a valid code: what the page once showed is not trusted.
        let posted = app
            .approve_from(&format!("203.0.113.{n}"), &params, &code)
            .await;
        for response in [app.show_page(&params).await, posted] {
            let (target, query) = redirect(&response);
            assert_eq!(target, LOOPBACK);
            assert_eq!(query("error").as_deref(), Some(error), "{params:?}");
            assert_eq!(query("state").as_deref(), Some("opaque state&value"));
            assert_eq!(query("iss").as_deref(), Some(PUBLIC_URL));
            assert_eq!(query("code"), None);
        }
    }
    let (_, query) = redirect(&app.show_page(&without(&good, "state")).await);
    assert_eq!(query("error").as_deref(), Some("invalid_request"));
    assert_eq!(query("state"), None);
    assert_approved(&app.approve(&good, &code).await);
}

// The sign-in code

#[tokio::test]
async fn no_sign_in_without_a_current_code() {
    let app = App::start().await;
    let params = app.authorize_params("app", HOSTED);
    // Nobody asked for a code yet.
    assert_page(&app.approve_from("203.0.113.1", &params, WRONG).await, 403);
    let code = app.sign_in_code().await;
    let wrong = app.approve_from("203.0.113.1", &params, WRONG).await;
    assert_page(&wrong, 403);
    assert!(wrong.body.contains("role=\"alert\"") && wrong.body.contains("<form"));
    assert_page(&app.approve_from("203.0.113.1", &params, "").await, 403);
    assert_approved(&app.approve_from("203.0.113.1", &params, &code).await);
    // Used.
    assert_page(&app.approve_from("203.0.113.1", &params, &code).await, 403);
}

#[tokio::test(flavor = "multi_thread")]
async fn parallel_guesses_from_many_addresses_burn_the_code() {
    let app = Arc::new(App::start().await);
    let params = app.authorize_params("app", HOSTED);
    let code = app.sign_in_code().await;
    let mut guesses = JoinSet::new();
    for n in 0..20 {
        let (app, params) = (Arc::clone(&app), params.clone());
        guesses.spawn(async move {
            app.approve_from(&format!("203.0.113.{n}"), &params, WRONG)
                .await
        });
    }
    for response in guesses.join_all().await {
        assert_page(&response, 403);
    }
    assert_page(&app.approve_from("198.51.100.1", &params, &code).await, 403);
}

#[tokio::test]
async fn a_sixth_post_from_one_address_is_429_and_not_counted_as_a_guess() {
    let app = App::start().await;
    let params = app.authorize_params("app", HOSTED);
    let code = app.sign_in_code().await;
    let invalid = without(&params, "client_id");
    // Requests refused for other reasons use up the address's allowance too.
    for _ in 0..5 {
        assert_page(&app.approve_from("203.0.113.1", &invalid, &code).await, 400);
    }
    for _ in 0..6 {
        assert_page(&app.approve_from("203.0.113.1", &params, WRONG).await, 429);
    }
    // Only the entry the tunnel added counts, not what the client claims.
    let spoofed = "198.51.100.9, 203.0.113.1";
    assert_page(&app.approve_from(spoofed, &params, &code).await, 429);
    // The pending code survived all of that.
    assert_approved(
        &app.approve_from("203.0.113.1, 198.51.100.1", &params, &code)
            .await,
    );
    assert!(log().text().contains("rate-limited"));
}

#[tokio::test]
async fn opening_the_page_is_limited_per_address_before_any_fetch() {
    let app = App::start().await;
    let params = app.authorize_params("app", HOSTED);
    let page = format!("/authorize?{}", encode(&params));
    let unknown = with(&params, "client_id", &app.client("missing"));
    let unknown = format!("/authorize?{}", encode(&unknown));
    let open = async |target: &str, ip: &str| {
        let headers = [HOST, ("X-Forwarded-For", ip)];
        send(app.addr, "GET", target, &headers, "").await.unwrap()
    };
    for _ in 0..30 {
        assert_page(&open(&unknown, "203.0.113.1").await, 400);
    }
    assert_page(&open(&page, "203.0.113.1").await, 429);
    assert_eq!(app.fetches.load(Ordering::SeqCst), 0);
    assert_page(&open(&page, "203.0.113.2").await, 200);
    // Opening pages does not use up the attempts to approve.
    let code = app.sign_in_code().await;
    assert_approved(&app.approve_from("203.0.113.1", &params, &code).await);
}

#[tokio::test]
async fn every_sign_in_request_logs_the_derived_client_address() {
    let app = App::start().await;
    let params = app.authorize_params("app", HOSTED);
    let page = format!("/authorize?{}", encode(&params));
    // The log is shared by every test here, so these addresses are used nowhere else.
    let forwarded = "192.0.2.66, 192.0.2.1";
    let headers = [HOST, ("X-Forwarded-For", forwarded)];
    let shown = send(app.addr, "GET", &page, &headers, "").await.unwrap();
    assert_page(&shown, 200);
    for status in [403, 403, 403, 403, 403, 429] {
        assert_page(&app.approve_from(forwarded, &params, WRONG).await, status);
    }
    assert_page(&app.show_page(&params).await, 200);

    let log = log().text();
    let lines = |method: &str, client: &str, forwarded: bool| {
        let start = format!("method=\"{method}\" client={client} peer=127.0.0.1:");
        let end = format!(" forwarded={forwarded}");
        log.lines()
            .filter(|line| line.contains("DEBUG") && line.contains("sign-in client address"))
            .filter(|line| line.contains(&start) && line.ends_with(&end))
            .count()
    };
    assert_eq!(lines("GET", "192.0.2.1", true), 1, "{log}");
    // The refused sixth attempt included.
    assert_eq!(lines("POST", "192.0.2.1", true), 6, "{log}");
    assert!(lines("GET", "127.0.0.1", false) >= 1, "{log}");
    assert!(!log.contains("192.0.2.66"), "a claimed address was logged");
    assert!(!log.contains(WRONG), "a typed code was logged");
}

// The token endpoint

#[tokio::test]
async fn token_requests_that_are_not_well_formed_are_refused() {
    let app = App::start().await;
    let good = app.code_grant("app", HOSTED, "unknown");
    assert_token_error(&app.token(&good).await, "invalid_grant");
    for name in [
        "grant_type",
        "code",
        "client_id",
        "redirect_uri",
        "resource",
        "code_verifier",
    ] {
        assert_token_error(&app.token(&without(&good, name)).await, "invalid_request");
        let mut repeated = good.clone();
        repeated.push((name, "again".into()));
        assert_token_error(&app.token(&repeated).await, "invalid_request");
    }
    let refresh = app.refresh_grant("app", "unknown");
    assert_token_error(&app.token(&refresh).await, "invalid_grant");
    for name in ["refresh_token", "client_id", "resource"] {
        assert_token_error(
            &app.token(&without(&refresh, name)).await,
            "invalid_request",
        );
    }
    let password = with(&good, "grant_type", "password");
    assert_token_error(&app.token(&password).await, "unsupported_grant_type");

    let json = [HOST, ("Content-Type", "application/json")];
    let response = send(app.addr, "POST", "/token", &json, "{}").await.unwrap();
    assert_token_error(&response, "invalid_request");
    let response = app.get("/token").await;
    assert_eq!(response.status, 405);
    assert_eq!(response.header("cache-control"), Some("no-store"));
}

#[tokio::test]
async fn reusing_a_code_or_a_refresh_token_ends_the_session() {
    let app = App::start().await;
    let sign_in = async || {
        let params = app.authorize_params("app", HOSTED);
        let sign_in_code = app.sign_in_code().await;
        let (_, query) = redirect(&app.approve(&params, &sign_in_code).await);
        let grant = app.code_grant("app", HOSTED, &query("code").unwrap());
        let issued = body(&app.token(&grant).await);
        let refresh = issued["refresh_token"].as_str().unwrap().to_owned();
        (grant, app.refresh_grant("app", &refresh))
    };

    let (code_grant, refresh_grant) = sign_in().await;
    assert_token_error(&app.token(&code_grant).await, "invalid_grant");
    assert_token_error(&app.token(&refresh_grant).await, "invalid_grant");

    let (_, refresh_grant) = sign_in().await;
    let other_client = with(&refresh_grant, "client_id", &app.client("code"));
    assert_token_error(&app.token(&other_client).await, "invalid_client");
    let renewed = body(&app.token(&refresh_grant).await);
    let newest = renewed["refresh_token"].as_str().unwrap();
    assert_token_error(&app.token(&refresh_grant).await, "invalid_grant");
    let newest = app.token(&app.refresh_grant("app", newest)).await;
    assert_token_error(&newest, "invalid_grant");
}
