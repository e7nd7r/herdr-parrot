//! Client ID Metadata Documents: a `client_id` is an https URL, and the
//! document there describes the client.
//!
//! Whoever opens the sign-in page chooses the URL, so the fetch is confined to
//! an allowlist of hosts, public addresses, and a small, quick, direct answer.

use std::{
    collections::HashMap,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use reqwest::{
    Client, ClientBuilder, Response, StatusCode, Url,
    dns::{Addrs, Name, Resolve, Resolving},
    header::{CACHE_CONTROL, CONTENT_TYPE, HeaderMap},
    redirect::Policy,
};
use serde::Deserialize;
use tokio::{sync::Semaphore, time::timeout};

const FETCH_TIMEOUT: Duration = Duration::from_secs(3);
/// Fetches running at once. Each new path on an allowed host causes a fetch, so
/// without a cap a stranger could use up the laptop's sockets.
const MAX_FETCHES: usize = 4;
const MAX_BODY: usize = 64 * 1024;
const DEFAULT_TTL: Duration = Duration::from_hours(1);
/// Long enough to spare a failing host repeated requests, short enough that a
/// passing problem does not keep a client out for long.
const FAILURE_TTL: Duration = Duration::from_mins(1);
/// Cache size past which failures are no longer remembered.
const MAX_CACHED: usize = 1000;
const MAX_TTL: Duration = Duration::from_hours(24);

/// The parts of a client's metadata document that are used.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ClientDocument {
    /// Equal to the URL the document was fetched from.
    pub client_id: String,
    /// Display name. Chosen by the client: escape it before showing it.
    pub client_name: Option<String>,
    /// Redirect URIs the client may use; never empty.
    pub redirect_uris: Vec<String>,
}

/// Why a client was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CimdError {
    /// Not an https URL with a path, in normal form, without userinfo, port or
    /// fragment.
    #[error("client_id is not a usable https URL")]
    InvalidUrl,
    /// Outside the allowlist.
    #[error("client host not allowed")]
    HostNotAllowed,
    /// No public address, no connection, or no complete answer in time.
    #[error("client document unreachable")]
    Unreachable,
    /// Too many other documents are being fetched.
    #[error("too many client documents being fetched")]
    Busy,
    /// Anything but `200`, redirects included.
    #[error("client document answered with an unexpected status")]
    UnexpectedStatus,
    /// Larger than a metadata document has any reason to be.
    #[error("client document too large")]
    TooLarge,
    /// Not JSON, or without the required fields.
    #[error("client document malformed")]
    Malformed,
    /// The document describes another client.
    #[error("client document names another client_id")]
    ClientIdMismatch,
}

/// Fetches and caches client documents.
pub struct ClientDocuments {
    http: Client,
    allowed_hosts: Vec<String>,
    cache: Mutex<HashMap<String, Cached>>,
    fetches: Semaphore,
    /// Only for tests: a stub cannot present a certificate for the host.
    plaintext: bool,
}

type FetchResult = Result<Arc<ClientDocument>, CimdError>;

struct Cached {
    result: FetchResult,
    expires_at: Instant,
}

impl ClientDocuments {
    /// `allowed_hosts` are the exact host names a `client_id` may have.
    ///
    /// # Errors
    /// When the TLS backend cannot be set up.
    pub fn new(allowed_hosts: Vec<String>) -> reqwest::Result<Self> {
        Self::with_lookup(allowed_hosts, Arc::new(system_lookup))
    }

    fn with_lookup(allowed_hosts: Vec<String>, lookup: Lookup) -> reqwest::Result<Self> {
        let http = base_client()
            .https_only(true)
            .dns_resolver(PublicResolver { lookup })
            .build()?;
        Ok(Self::with_client(http, allowed_hosts, false))
    }

    /// Fetches every document over plain HTTP from the stub at `address`,
    /// whatever its host, within the usual limits. Not for production: nothing
    /// proves who answers.
    ///
    /// # Errors
    /// When the HTTP client cannot be built.
    #[doc(hidden)]
    pub fn over_plain_http_for_tests(
        allowed_hosts: Vec<String>,
        address: SocketAddr,
    ) -> reqwest::Result<Self> {
        let hosts = allowed_hosts.iter();
        let http = hosts
            .fold(base_client(), |client, host| client.resolve(host, address))
            .build()?;
        Ok(Self::with_client(http, allowed_hosts, true))
    }

    fn with_client(http: Client, allowed_hosts: Vec<String>, plaintext: bool) -> Self {
        Self {
            http,
            allowed_hosts,
            cache: Mutex::default(),
            fetches: Semaphore::new(MAX_FETCHES),
            plaintext,
        }
    }

    /// The document of `client_id`, from the cache or the network.
    ///
    /// # Errors
    /// See [`CimdError`]. A failed fetch is remembered for a minute.
    pub async fn get(&self, client_id: &str) -> Result<Arc<ClientDocument>, CimdError> {
        self.get_at(client_id, Instant::now()).await
    }

    async fn get_at(
        &self,
        client_id: &str,
        now: Instant,
    ) -> Result<Arc<ClientDocument>, CimdError> {
        let url = self.validate(client_id)?;
        if let Some(cached) = self.cached(client_id, now) {
            return cached;
        }
        // Waiting is bounded too, or a flood would leave requests piling up.
        let Ok(Ok(_permit)) = timeout(FETCH_TIMEOUT, self.fetches.acquire()).await else {
            return Err(CimdError::Busy);
        };
        // Another request may have fetched the same document meanwhile.
        if let Some(cached) = self.cached(client_id, now) {
            return cached;
        }
        let host = url.host_str().unwrap_or_default().to_owned();
        let (result, ttl) = match self.fetch(url, client_id).await {
            Ok((document, ttl)) => {
                tracing::info!(host, outcome = "fetched", "client document");
                (Ok(Arc::new(document)), ttl)
            }
            Err(error) => {
                tracing::warn!(host, outcome = %error, "client document");
                (Err(error), FAILURE_TTL)
            }
        };
        let mut cache = self.cache();
        cache.retain(|_, cached| cached.expires_at > now);
        // Anyone can cause failures under any number of names, but only real
        // clients have documents, so only failures need a cap.
        if !ttl.is_zero() && (result.is_ok() || cache.len() < MAX_CACHED) {
            let cached = Cached {
                result: result.clone(),
                expires_at: now + ttl,
            };
            cache.insert(client_id.to_owned(), cached);
        }
        result
    }

    fn cached(&self, client_id: &str, now: Instant) -> Option<FetchResult> {
        let cache = self.cache();
        let cached = cache.get(client_id).filter(|c| c.expires_at > now)?;
        Some(cached.result.clone())
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, HashMap<String, Cached>> {
        // Entries are inserted whole, so a panic elsewhere cannot corrupt them.
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn validate(&self, client_id: &str) -> Result<Url, CimdError> {
        let url = Url::parse(client_id).map_err(|_| CimdError::InvalidUrl)?;
        // Requiring the normal form rejects dot segments, stray whitespace,
        // odd host spellings and empty userinfo in one comparison.
        let usable = url.as_str() == client_id
            && url.scheme() == "https"
            && url.path() != "/"
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            // Only a test stub has a port of its own. Any other port would let
            // the caller probe the host's ports from here.
            && (self.plaintext || url.port().is_none());
        if !usable {
            return Err(CimdError::InvalidUrl);
        }
        // Only names: an IP literal is connected to directly, without asking
        // the resolver that filters addresses.
        match url.domain() {
            Some(host) if self.allowed_hosts.iter().any(|allowed| allowed == host) => Ok(url),
            _ => Err(CimdError::HostNotAllowed),
        }
    }

    async fn fetch(
        &self,
        mut url: Url,
        client_id: &str,
    ) -> Result<(ClientDocument, Duration), CimdError> {
        if self.plaintext {
            // Cannot fail between two web schemes.
            let _ = url.set_scheme("http");
        }
        let response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|_| CimdError::Unreachable)?;
        if response.status() != StatusCode::OK {
            return Err(CimdError::UnexpectedStatus);
        }
        if !is_json(response.headers()) {
            return Err(CimdError::Malformed);
        }
        let ttl = time_to_live(response.headers());
        let body = read_capped(response).await?;
        let document: ClientDocument =
            serde_json::from_slice(&body).map_err(|_| CimdError::Malformed)?;
        if document.client_id != client_id {
            return Err(CimdError::ClientIdMismatch);
        }
        if document.redirect_uris.is_empty() {
            return Err(CimdError::Malformed);
        }
        Ok((document, ttl))
    }
}

/// Limits that hold for every fetch. A redirect or a proxy would move the
/// request to a host nobody vetted.
fn base_client() -> ClientBuilder {
    Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .timeout(FETCH_TIMEOUT)
}

async fn read_capped(mut response: Response) -> Result<Vec<u8>, CimdError> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| CimdError::Unreachable)? {
        if body.len() + chunk.len() > MAX_BODY {
            return Err(CimdError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn is_json(headers: &HeaderMap) -> bool {
    let value = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    let essence = value
        .and_then(|value| value.split(';').next())
        .unwrap_or_default();
    let essence = essence.trim().to_ascii_lowercase();
    essence == "application/json" || essence.ends_with("+json")
}

/// How long the response may be reused: its `max-age`, within bounds.
fn time_to_live(headers: &HeaderMap) -> Duration {
    let mut ttl = DEFAULT_TTL;
    let values = headers
        .get_all(CACHE_CONTROL)
        .iter()
        .filter_map(|value| value.to_str().ok());
    for directive in values.flat_map(|value| value.split(',')) {
        let directive = directive.trim().to_ascii_lowercase();
        if directive == "no-store" || directive == "no-cache" {
            return Duration::ZERO;
        }
        let max_age = directive
            .strip_prefix("max-age=")
            .and_then(|age| age.parse().ok());
        if let Some(seconds) = max_age {
            ttl = Duration::from_secs(seconds).min(MAX_TTL);
        }
    }
    ttl
}

type LookupResult = Pin<Box<dyn Future<Output = io::Result<Vec<IpAddr>>> + Send>>;
type Lookup = Arc<dyn Fn(String) -> LookupResult + Send + Sync>;

fn system_lookup(host: String) -> LookupResult {
    Box::pin(async move {
        Ok(tokio::net::lookup_host((host, 0))
            .await?
            .map(|address| address.ip())
            .collect())
    })
}

/// Hands the HTTP client only public addresses. Filtering here, rather than
/// checking the name beforehand, leaves no second lookup that could answer
/// differently.
struct PublicResolver {
    lookup: Lookup,
}

impl Resolve for PublicResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let found = (self.lookup)(name.as_str().to_owned());
        Box::pin(async move {
            let mut addresses = found.await?;
            addresses.retain(|address| is_public(*address));
            if addresses.is_empty() {
                return Err("no public address".into());
            }
            // Port 0 is replaced by the URL's port.
            let addresses: Addrs = Box::new(
                addresses
                    .into_iter()
                    .map(|address| SocketAddr::new(address, 0)),
            );
            Ok(addresses)
        })
    }
}

fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_v4(address),
        IpAddr::V6(address) => is_public_v6(address),
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    let special = a == 0
        || a >= 240
        || address.is_loopback()
        || address.is_private()
        || address.is_link_local()
        || address.is_multicast()
        || address.is_documentation()
        // Carrier-grade NAT, which Tailscale also uses for its peers.
        || (a == 100 && b & 0xc0 == 64)
        // Protocol assignments and benchmarking.
        || (a, b, c) == (192, 0, 0)
        || (a == 198 && b & 0xfe == 18);
    !special
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    let [.., high, low] = segments;
    let [a, b] = high.to_be_bytes();
    let [c, d] = low.to_be_bytes();
    let embedded = Ipv4Addr::new(a, b, c, d);
    match segments {
        // IPv4-mapped and NAT64 addresses reach the IPv4 address they carry.
        [0, 0, 0, 0, 0, 0xffff, ..] | [0x64, 0xff9b, 0, 0, 0, 0, ..] => is_public_v4(embedded),
        // Special-purpose blocks (Teredo included), documentation and 6to4.
        [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] | [0x3fff, 0..=0xfff, ..] => false,
        // Everything public is in 2000::/3; loopback, unspecified, unique
        // local, link-local and multicast addresses are all outside it.
        [first, ..] => first & 0xe000 == 0x2000,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;

    /// Answers every connection with the same bytes and counts them.
    struct Stub {
        address: SocketAddr,
        connections: Arc<AtomicUsize>,
    }

    impl Stub {
        async fn start(answer: impl FnOnce(u16) -> String) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let answer = answer(address.port());
            let connections = Arc::new(AtomicUsize::new(0));
            let counter = Arc::clone(&connections);
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    counter.fetch_add(1, Ordering::SeqCst);
                    let answer = answer.clone();
                    tokio::spawn(async move {
                        let mut request = [0; 4096];
                        let _ = stream.read(&mut request).await;
                        let _ = stream.write_all(answer.as_bytes()).await;
                        if answer.is_empty() {
                            // Keep the connection open without ever answering.
                            std::future::pending::<()>().await;
                        }
                    });
                }
            });
            Self {
                address,
                connections,
            }
        }

        fn client_id(&self) -> String {
            client_id(self.address.port())
        }

        fn connections(&self) -> usize {
            self.connections.load(Ordering::SeqCst)
        }

        fn documents(&self) -> ClientDocuments {
            ClientDocuments::over_plain_http_for_tests(hosts(), self.address).unwrap()
        }

        async fn get(&self) -> Result<Arc<ClientDocument>, CimdError> {
            self.documents().get(&self.client_id()).await
        }
    }

    fn hosts() -> Vec<String> {
        vec!["claude.ai".into(), "claude.com".into()]
    }

    fn client_id(port: u16) -> String {
        format!("https://claude.ai:{port}/oauth/client")
    }

    fn document(client_id: &str) -> String {
        serde_json::json!({
            "client_id": client_id,
            "client_name": "Claude Code",
            "redirect_uris": ["http://localhost/callback"],
            "token_endpoint_auth_method": "none",
        })
        .to_string()
    }

    fn http(status: &str, headers: &str, body: &str) -> String {
        let length = body.len();
        format!(
            "HTTP/1.1 {status}\r\ncontent-length: {length}\r\nconnection: close\r\n{headers}\r\n{body}"
        )
    }

    fn json(headers: &str, body: &str) -> String {
        http(
            "200 OK",
            &format!("content-type: application/json\r\n{headers}"),
            body,
        )
    }

    #[tokio::test]
    async fn valid_document_is_returned() {
        let stub = Stub::start(|port| json("", &document(&client_id(port)))).await;
        let document = stub.get().await.unwrap();
        assert_eq!(document.client_id, stub.client_id());
        assert_eq!(document.client_name.as_deref(), Some("Claude Code"));
        assert_eq!(document.redirect_uris, ["http://localhost/callback"]);
    }

    #[tokio::test]
    async fn document_naming_another_client_is_refused() {
        let stub = Stub::start(|_| json("", &document("https://claude.ai/other"))).await;
        assert_eq!(stub.get().await, Err(CimdError::ClientIdMismatch));
    }

    #[tokio::test]
    async fn body_is_capped_at_64_kb() {
        let padded = |port, size: usize| {
            let body = document(&client_id(port));
            format!("{body}{}", " ".repeat(size - body.len()))
        };
        let stub = Stub::start(|port| json("", &padded(port, MAX_BODY))).await;
        assert!(stub.get().await.is_ok());
        let stub = Stub::start(|port| json("", &padded(port, MAX_BODY + 1))).await;
        assert_eq!(stub.get().await, Err(CimdError::TooLarge));

        // Without a declared length the cap still applies.
        let stub = Stub::start(|port| {
            let body = padded(port, MAX_BODY + 1);
            format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n{body}")
        })
        .await;
        assert_eq!(stub.get().await, Err(CimdError::TooLarge));
    }

    #[tokio::test]
    async fn redirects_are_not_followed() {
        let target = Stub::start(|port| json("", &document(&client_id(port)))).await;
        let location = format!("location: http://{}/oauth/client\r\n", target.address);
        let stub = Stub::start(|_| http("302 Found", &location, "")).await;
        assert_eq!(stub.get().await, Err(CimdError::UnexpectedStatus));
        assert_eq!(target.connections(), 0);
    }

    #[tokio::test]
    async fn anything_but_a_complete_json_document_is_refused() {
        let no_uris = |port| {
            serde_json::json!({ "client_id": client_id(port), "redirect_uris": [] }).to_string()
        };
        let stub = Stub::start(|port| json("", &no_uris(port))).await;
        assert_eq!(stub.get().await, Err(CimdError::Malformed));
        let stub = Stub::start(|_| json("", "{}")).await;
        assert_eq!(stub.get().await, Err(CimdError::Malformed));
        let stub = Stub::start(|port| {
            http(
                "200 OK",
                "content-type: text/html\r\n",
                &document(&client_id(port)),
            )
        })
        .await;
        assert_eq!(stub.get().await, Err(CimdError::Malformed));
        let stub = Stub::start(|port| {
            http(
                "404 Not Found",
                "content-type: application/json\r\n",
                &document(&client_id(port)),
            )
        })
        .await;
        assert_eq!(stub.get().await, Err(CimdError::UnexpectedStatus));
    }

    #[tokio::test]
    async fn a_silent_server_times_out() {
        let stub = Stub::start(|_| String::new()).await;
        assert_eq!(stub.get().await, Err(CimdError::Unreachable));
        assert_eq!(stub.connections(), 1);
    }

    #[tokio::test]
    async fn documents_are_cached_until_max_age() {
        let stub = Stub::start(|port| {
            json(
                "cache-control: public, max-age=300\r\n",
                &document(&client_id(port)),
            )
        })
        .await;
        let documents = stub.documents();
        let start = Instant::now();
        for (seconds, connections) in [(0, 1), (299, 1), (300, 2), (599, 2)] {
            let now = start + Duration::from_secs(seconds);
            documents.get_at(&stub.client_id(), now).await.unwrap();
            assert_eq!(stub.connections(), connections, "after {seconds} s");
        }
    }

    #[tokio::test]
    async fn only_a_few_fetches_run_at_once() {
        let stub = Stub::start(|_| String::new()).await;
        let documents = Arc::new(stub.documents());
        let mut requests = tokio::task::JoinSet::new();
        for n in 0..20 {
            let documents = Arc::clone(&documents);
            let client_id = format!("{}/{n}", stub.client_id());
            requests.spawn(async move { documents.get(&client_id).await });
        }
        tokio::time::sleep(FETCH_TIMEOUT / 2).await;
        assert_eq!(stub.connections(), MAX_FETCHES);
        // Nobody queues for longer than one fetch may take, plus their own.
        let results = tokio::time::timeout(FETCH_TIMEOUT * 3, requests.join_all());
        let results = results.await.unwrap();
        let busy = results.iter().filter(|r| **r == Err(CimdError::Busy));
        assert!(busy.count() >= 20 - 2 * MAX_FETCHES);
    }

    #[tokio::test]
    async fn requests_waiting_for_the_same_document_share_one_fetch() {
        let stub = Stub::start(|port| json("", &document(&client_id(port)))).await;
        let documents = Arc::new(stub.documents());
        let mut requests = tokio::task::JoinSet::new();
        for _ in 0..40 {
            let documents = Arc::clone(&documents);
            let client_id = stub.client_id();
            requests.spawn(async move { documents.get(&client_id).await.is_ok() });
        }
        assert!(requests.join_all().await.into_iter().all(|ok| ok));
        assert!(stub.connections() <= MAX_FETCHES, "{}", stub.connections());
    }

    #[tokio::test]
    async fn failures_are_cached_for_a_minute() {
        let stub = Stub::start(|_| http("500 Oops", "", "")).await;
        let documents = stub.documents();
        let start = Instant::now();
        for (seconds, connections) in [(0, 1), (59, 1), (60, 2)] {
            let now = start + Duration::from_secs(seconds);
            let result = documents.get_at(&stub.client_id(), now).await;
            assert_eq!(result, Err(CimdError::UnexpectedStatus));
            assert_eq!(stub.connections(), connections, "after {seconds} s");
        }
    }

    #[tokio::test]
    async fn remembered_failures_are_bounded_and_do_not_crowd_out_documents() {
        let stub = Stub::start(|port| json("", &document(&client_id(port)))).await;
        let documents = stub.documents();
        let now = Instant::now();
        for n in 0..MAX_CACHED {
            let cached = Cached {
                result: Err(CimdError::UnexpectedStatus),
                expires_at: now + FAILURE_TTL,
            };
            documents.cache().insert(n.to_string(), cached);
        }
        // The document names another client_id, so this fetch fails.
        let other = format!("{}/other", stub.client_id());
        assert!(documents.get_at(&other, now).await.is_err());
        assert_eq!(documents.cache().len(), MAX_CACHED);
        for _ in 0..2 {
            documents.get_at(&stub.client_id(), now).await.unwrap();
        }
        assert_eq!(stub.connections(), 2, "the document was cached");
    }

    #[test]
    fn time_to_live_follows_cache_control_within_bounds() {
        for (value, seconds) in [
            (None, 3600),
            (Some("public"), 3600),
            (Some("max-age=nonsense"), 3600),
            (Some("public, Max-Age=300"), 300),
            (Some("max-age=0"), 0),
            (Some("max-age=999999999"), 24 * 3600),
            (Some("no-store, max-age=300"), 0),
        ] {
            let mut headers = HeaderMap::new();
            if let Some(value) = value {
                headers.insert(CACHE_CONTROL, value.parse().unwrap());
            }
            assert_eq!(time_to_live(&headers).as_secs(), seconds, "{value:?}");
        }
    }

    #[tokio::test]
    async fn hosts_outside_the_allowlist_are_refused_without_a_lookup() {
        let lookup: Lookup = Arc::new(|host| panic!("looked up {host}"));
        let documents = ClientDocuments::with_lookup(hosts(), lookup).unwrap();
        for client_id in [
            "https://evil.example/client",
            "https://claude.ai.evil.example/client",
            "https://sub.claude.ai/client",
            "https://127.0.0.1/client",
            "https://[::1]/client",
        ] {
            let result = documents.get(client_id).await;
            assert_eq!(result, Err(CimdError::HostNotAllowed), "{client_id}");
        }
        for client_id in [
            "http://claude.ai/client",
            "https://claude.ai",
            "https://claude.ai/",
            "https://user@claude.ai/client",
            "https://user:pw@claude.ai/client",
            "https://claude.ai/client#fragment",
            "https://claude.ai/a/../client",
            "https://claude.ai:25/client",
            "https://claude.ai:8443/client",
            "https://CLAUDE.ai/client",
            " https://claude.ai/client",
            "claude",
            "",
        ] {
            let result = documents.get(client_id).await;
            assert_eq!(result, Err(CimdError::InvalidUrl), "{client_id}");
        }
    }

    #[tokio::test]
    async fn ip_literals_are_refused_even_when_allowlisted() {
        let documents = ClientDocuments::new(vec!["127.0.0.1".into(), "[::1]".into()]).unwrap();
        for client_id in ["https://127.0.0.1/client", "https://[::1]/client"] {
            assert_eq!(
                documents.get(client_id).await,
                Err(CimdError::HostNotAllowed)
            );
        }
    }

    #[tokio::test]
    async fn names_resolving_to_private_addresses_are_never_connected_to() {
        for address in ["127.0.0.1", "10.0.0.1", "::ffff:127.0.0.1"] {
            let stub = Stub::start(|port| json("", &document(&client_id(port)))).await;
            let address: IpAddr = address.parse().unwrap();
            let lookups = Arc::new(AtomicUsize::new(0));
            let counter = Arc::clone(&lookups);
            let lookup: Lookup = Arc::new(move |_| {
                counter.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move { Ok(vec![address]) })
            });
            // The stub is on a port of its own, which only plain HTTP allows.
            // There, a connection would even yield a valid document.
            let resolver = PublicResolver {
                lookup: Arc::clone(&lookup),
            };
            let http = base_client().dns_resolver(resolver).build().unwrap();
            let documents = ClientDocuments {
                http,
                ..stub.documents()
            };
            let started = Instant::now();
            assert_eq!(
                documents.get(&stub.client_id()).await,
                Err(CimdError::Unreachable)
            );
            // Refused by the resolver, not by a connection attempt timing out.
            assert!(started.elapsed() < FETCH_TIMEOUT / 2, "{address}");
            assert_eq!(lookups.load(Ordering::SeqCst), 1);
            assert_eq!(stub.connections(), 0, "{address}");

            // Production asks the same resolver.
            let documents = ClientDocuments::with_lookup(hosts(), lookup).unwrap();
            let result = documents.get("https://claude.ai/client").await;
            assert_eq!(result, Err(CimdError::Unreachable));
            assert_eq!(lookups.load(Ordering::SeqCst), 2);
        }
    }

    #[tokio::test]
    async fn resolver_keeps_only_the_public_addresses() {
        let lookup: Lookup = Arc::new(|_| {
            Box::pin(async {
                Ok(["10.0.0.1", "160.79.104.10", "fe80::1"]
                    .map(|a| a.parse().unwrap())
                    .to_vec())
            })
        });
        let resolver = PublicResolver { lookup };
        let found = resolver
            .resolve("claude.ai".parse().unwrap())
            .await
            .ok()
            .unwrap();
        assert_eq!(
            found.collect::<Vec<_>>(),
            ["160.79.104.10:0".parse().unwrap()]
        );
    }

    #[test]
    fn only_public_addresses_are_public() {
        for address in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "127.9.9.9",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.1",
            "192.0.2.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.0.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::7f00:1",
            "::ffff:10.0.0.1",
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
            "64:ff9b:1::1",
            "100::1",
            "2001::1",
            "2001:db8::1",
            "2002:a00:1::1",
            "3fff::1",
            "fc00::1",
            "fd7a:115c:a1e0::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
        ] {
            assert!(!is_public(address.parse().unwrap()), "{address}");
        }
        for address in [
            "1.1.1.1",
            "100.63.255.255",
            "100.128.0.1",
            "160.79.104.10",
            "172.32.0.1",
            "198.20.0.1",
            "::ffff:1.1.1.1",
            "64:ff9b::101:101",
            "2606:4700::1111",
            "2001:4860:4860::8888",
        ] {
            assert!(is_public(address.parse().unwrap()), "{address}");
        }
    }
}
