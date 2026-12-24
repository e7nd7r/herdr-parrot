//! `/authorize`: the page shown to the user, the one-time code that approves a
//! sign-in, its limits, and the authorization codes that result.

use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
    fmt::Write as _,
    net::{IpAddr, Ipv6Addr, SocketAddr},
    sync::{Mutex as StdMutex, PoisonError},
    time::{Duration, Instant},
};

use axum::{
    Form,
    extract::{
        ConnectInfo, Query, State,
        rejection::{FormRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use reqwest::Url;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;

use super::{
    OAuth, Outcome, Params,
    cimd::CimdError,
    random_bytes, random_token,
    redirect::{self, AllowedRedirect},
    sha256_hex, unix_now,
};

/// Seconds an authorization code stays redeemable.
pub const AUTHORIZATION_CODE_TTL: u64 = 60;

/// Response headers of the sign-in page. Framing would let another site
/// trick the user into approving; caching would keep the request's parameters.
pub const CONSENT_HEADERS: [(&str, &str); 4] = [
    ("content-type", "text/html; charset=utf-8"),
    ("content-security-policy", "frame-ancestors 'none'"),
    ("x-frame-options", "DENY"),
    ("cache-control", "no-store"),
];

/// Parameters of an authorization request, posted back by the page's form.
#[derive(Clone)]
pub struct AuthorizeParams {
    /// `code`.
    pub response_type: String,
    /// URL of the client's metadata document.
    pub client_id: String,
    /// Where the result goes.
    pub redirect_uri: String,
    /// Opaque client value, returned unchanged.
    pub state: String,
    /// PKCE challenge.
    pub code_challenge: String,
    /// `S256`.
    pub code_challenge_method: String,
    /// Resource the token is for.
    pub resource: String,
}

/// The sign-in page. Static HTML without scripts; every value is escaped.
pub struct ConsentPage<'a> {
    /// Name from the client's document, if it has one.
    pub client_name: Option<&'a str>,
    /// Host of the client's document: the part of its identity that is verified.
    pub client_host: &'a str,
    /// This server's public URL.
    pub public_url: &'a str,
    /// Where the sign-in result goes.
    pub redirect: &'a AllowedRedirect,
    /// The request, repeated as hidden fields.
    pub params: &'a AuthorizeParams,
    /// Shown above the form, for example after a wrong code.
    pub message: Option<&'a str>,
}

impl ConsentPage<'_> {
    /// The complete HTML document.
    #[must_use]
    pub fn render(&self) -> String {
        let client_host = escape(self.client_host);
        // `bdi` keeps right-to-left characters in the name from reordering the
        // verified host next to it.
        let client = match self.client_name {
            Some(name) => format!("<bdi>{}</bdi> ({client_host})", escape(name)),
            None => client_host.into_owned(),
        };
        let mut html = format!(
            "<p>{client} wants access to herdr-parrot at {}.</p>\n\
             <p>The sign-in result goes to <strong>{}</strong>.</p>\n",
            escape(self.public_url),
            escape(self.redirect.host()),
        );
        if self.redirect.is_loopback() {
            html.push_str(
                "<p><strong>Warning:</strong> the result goes to a program on this computer. \
                 Any program on this computer can listen on that port, so approve \
                 only if you just started the sign-in from Claude Code.</p>\n",
            );
        }
        if let Some(message) = self.message {
            let _ = writeln!(html, "<p role=\"alert\">{}</p>", escape(message));
        }
        html.push_str("<form method=\"post\" action=\"/authorize\">\n");
        let params = self.params;
        for (name, value) in [
            ("response_type", &params.response_type),
            ("client_id", &params.client_id),
            ("redirect_uri", &params.redirect_uri),
            ("state", &params.state),
            ("code_challenge", &params.code_challenge),
            ("code_challenge_method", &params.code_challenge_method),
            ("resource", &params.resource),
        ] {
            let value = escape(value);
            let _ = writeln!(
                html,
                "<input type=\"hidden\" name=\"{name}\" value=\"{value}\">"
            );
        }
        html.push_str(
            "<p><label>Code from <code>herdr-parrot auth code</code> on your laptop:\n\
             <input type=\"text\" name=\"code\" required autofocus autocomplete=\"off\" \
             autocapitalize=\"characters\" spellcheck=\"false\"></label></p>\n\
             <button type=\"submit\">Approve</button>\n</form>\n",
        );
        document(&html)
    }
}

/// A complete page around `body`, which must already be escaped.
fn document(body: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>Sign in to herdr-parrot</title>\n</head>\n<body>\n\
         <h1>Sign in to herdr-parrot</h1>\n{body}</body>\n</html>\n"
    )
}

/// Escapes text for HTML content and quoted attribute values.
fn escape(text: &str) -> Cow<'_, str> {
    if !text.contains(['&', '<', '>', '"', '\'']) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// What an authorization code is bound to; redemption must present the same.
#[derive(Debug, Clone)]
pub struct CodeBinding {
    /// Client the code was issued to.
    pub client_id: String,
    /// Exact redirect URI, port included.
    pub redirect_uri: String,
    /// S256 challenge.
    pub code_challenge: String,
    /// Resource the token is for.
    pub resource: String,
}

pub(super) struct CodeRecord {
    pub(super) binding: CodeBinding,
    pub(super) expires_at: u64,
    /// Refresh-token family the code produced. Kept so that a second
    /// redemption, a sign that the code leaked, can revoke it.
    pub(super) redeemed_as: Option<String>,
}

/// Outstanding authorization codes, in memory only, keyed by hash.
#[derive(Default)]
pub(super) struct AuthorizationCodes(HashMap<String, CodeRecord>);

impl AuthorizationCodes {
    pub(super) fn issue(
        &mut self,
        binding: CodeBinding,
        now: u64,
    ) -> Result<String, getrandom::Error> {
        self.0.retain(|_, record| record.expires_at > now);
        let code = random_token()?;
        let expires_at = now + AUTHORIZATION_CODE_TTL;
        self.0.insert(
            sha256_hex(&code),
            CodeRecord {
                binding,
                expires_at,
                redeemed_as: None,
            },
        );
        Ok(code)
    }

    pub(super) fn get_mut(&mut self, code: &str) -> Option<&mut CodeRecord> {
        self.0.get_mut(&sha256_hex(code))
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}

/// Characters of a sign-in code: none that look alike.
const CODE_ALPHABET: &[u8; 31] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 8;
const CODE_TTL: Duration = Duration::from_mins(5);
const MAX_FAILURES: u32 = 5;

/// The pending sign-in code, if any. Whoever types it proves access to the
/// laptop's terminal.
#[derive(Default)]
pub struct SignInCode(Mutex<Option<PendingCode>>);

struct PendingCode {
    sha256: [u8; 32],
    expires_at: Instant,
    failures: u32,
}

/// Result of [`SignInCode::redeem`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInCheck {
    /// The code was right and is now used up.
    Accepted,
    /// The code was checked and wrong.
    Wrong,
    /// Nothing to check against: none asked for, expired, used, or guessed at
    /// too often.
    NoCode,
}

impl SignInCode {
    /// Creates a code valid for 5 minutes, replacing any earlier one.
    ///
    /// # Errors
    /// When the operating system's random source fails.
    pub async fn issue(&self, now: Instant) -> Result<String, getrandom::Error> {
        let mut code = String::with_capacity(CODE_LEN + 1);
        while code.len() < CODE_LEN {
            // Values past the end of the alphabet are drawn again; wrapping
            // them around would favour some characters.
            let [byte] = random_bytes::<1>()?;
            if let Some(symbol) = CODE_ALPHABET.get(usize::from(byte & 0x1f)) {
                code.push(char::from(*symbol));
            }
        }
        *self.0.lock().await = Some(PendingCode {
            sha256: Sha256::digest(&code).into(),
            expires_at: now + CODE_TTL,
            failures: 0,
        });
        code.insert(CODE_LEN / 2, '-');
        Ok(code)
    }

    /// Checks a typed code, ignoring case, spaces and dashes. The lock is held
    /// from the check to the count, so parallel guesses cannot exceed the limit.
    pub async fn redeem(&self, typed: &str, now: Instant) -> SignInCheck {
        let typed: String = typed
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let typed: [u8; 32] = Sha256::digest(&typed).into();

        let mut slot = self.0.lock().await;
        let Some(pending) = slot.as_mut().filter(|code| code.expires_at > now) else {
            *slot = None;
            return SignInCheck::NoCode;
        };
        if pending.sha256.ct_eq(&typed).into() {
            *slot = None;
            return SignInCheck::Accepted;
        }
        pending.failures += 1;
        if pending.failures >= MAX_FAILURES {
            *slot = None;
        }
        SignInCheck::Wrong
    }

    /// Forgets the pending code.
    pub async fn clear(&self) {
        *self.0.lock().await = None;
    }
}

/// Attempts to approve a sign-in, per address and window.
pub(super) const MAX_APPROVALS: usize = 5;
/// Times the page may be opened, per address and window. Looser: opening it
/// checks no code, but may cause a fetch.
pub(super) const MAX_PAGES: usize = 30;
const WINDOW: Duration = Duration::from_mins(10);
/// Addresses a [`RateLimiter`] remembers. Bounds its memory.
pub const MAX_ADDRESSES: usize = 10_000;

/// Limits requests per client address in any 10 minutes.
///
/// It slows down a single address. Guessing is stopped by the failure count of
/// [`SignInCode`], which no number of addresses gets around.
pub struct RateLimiter {
    max_requests: usize,
    seen: StdMutex<Seen>,
}

#[derive(Default)]
struct Seen {
    clients: HashMap<IpAddr, Requests>,
    /// Every client once, by its last request, so that the oldest is found
    /// without walking them all.
    by_last_request: BTreeSet<(Instant, IpAddr)>,
}

struct Requests {
    /// Refused ones included.
    last: Instant,
    allowed: Vec<Instant>,
}

impl Seen {
    fn forget_oldest(&mut self) {
        if let Some((_, address)) = self.by_last_request.pop_first() {
            self.clients.remove(&address);
        }
    }
}

impl RateLimiter {
    /// Allows `max_requests` per address.
    #[must_use]
    pub fn new(max_requests: usize) -> Self {
        Self {
            max_requests,
            seen: StdMutex::default(),
        }
    }

    /// Records a request, unless the address has used up its allowance. A full
    /// limiter forgets the address that has been quiet for longest: refusing
    /// new ones would let anyone with enough addresses keep the owner out.
    pub fn allow(&self, address: IpAddr, now: Instant) -> bool {
        let address = network(address);
        // Nothing below panics halfway through an update.
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        // Each address is removed once per time it was added, so a flood
        // cannot make one request pay for all of them.
        while let Some((last, _)) = seen.by_last_request.first()
            && now.duration_since(*last) >= WINDOW
        {
            seen.forget_oldest();
        }
        let mut allowed = match seen.clients.remove(&address) {
            Some(requests) => {
                seen.by_last_request.remove(&(requests.last, address));
                requests.allowed
            }
            None => Vec::new(),
        };
        if seen.clients.len() >= MAX_ADDRESSES {
            seen.forget_oldest();
        }
        allowed.retain(|time| now.duration_since(*time) < WINDOW);
        let is_allowed = allowed.len() < self.max_requests;
        if is_allowed {
            allowed.push(now);
        }
        seen.by_last_request.insert((now, address));
        seen.clients
            .insert(address, Requests { last: now, allowed });
        is_allowed
    }
}

/// What counts as one client: an IPv4 address, or an IPv6 /64, the smallest
/// block a subscriber gets and can pick any number of addresses from.
fn network(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(v6) => Ipv6Addr::from_bits(v6.to_bits() >> 64 << 64).into(),
        v4 @ IpAddr::V4(_) => v4,
    }
}

/// The address a request came from. A tunnel connects from loopback and
/// appends the real address as the last `X-Forwarded-For` entry; earlier
/// entries, and the header on any other connection, are the client's own claim.
fn client_address(peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
    let peer = peer.ip().to_canonical();
    if !peer.is_loopback() {
        return peer;
    }
    headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .and_then(|value| value.to_str().ok()?.rsplit(',').next()?.trim().parse().ok())
        .map_or(peer, |address: IpAddr| address.to_canonical())
}

/// [`client_address`], logged so that an operator can see whether the tunnel
/// passes the real address on. The header itself is the client's to write, so
/// only its presence is logged.
fn log_client_address(method: &'static str, peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
    let address = client_address(peer, headers);
    tracing::debug!(
        method,
        client = %address,
        %peer,
        forwarded = headers.contains_key("x-forwarded-for"),
        "sign-in client address"
    );
    address
}

/// An authorization request that passed every check.
struct ValidRequest {
    client_name: Option<String>,
    client_host: String,
    redirect: AllowedRedirect,
    params: AuthorizeParams,
}

/// Why an authorization request cannot go on.
enum Refusal {
    /// The client or its redirect URI is not to be trusted, so the browser
    /// must not be sent there.
    Page(&'static str),
    /// Reported to the client through the browser.
    Redirect {
        to: AllowedRedirect,
        error: &'static str,
        state: Option<String>,
    },
}

/// `GET /authorize`: shows the page. Never approves anything.
pub(super) async fn show(
    State(oauth): State<OAuth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    query: Result<Query<Vec<(String, String)>>, QueryRejection>,
) -> Response {
    // Before anything else, because an unknown client causes a fetch.
    let address = log_client_address("GET", peer, &headers);
    if !oauth.0.pages.allow(address, Instant::now()) {
        return too_many_requests();
    }
    let params = Params(query.map_or_else(|_| Vec::new(), |Query(params)| params));
    match validate(&oauth, &params).await {
        Ok(request) => page(&oauth, &request, StatusCode::OK, None),
        Err(refusal) => refuse(&oauth, refusal),
    }
}

/// `POST /authorize`: approves if the sign-in code is right. The form's values
/// come from the browser, so they are checked as if the page had never been.
pub(super) async fn approve(
    State(oauth): State<OAuth>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    form: Result<Form<Vec<(String, String)>>, FormRejection>,
) -> Response {
    // Before anything else, so that a flood costs neither fetches nor guesses.
    let address = log_client_address("POST", peer, &headers);
    if !oauth.0.approvals.allow(address, Instant::now()) {
        return too_many_requests();
    }
    let params = Params(form.map_or_else(|_| Vec::new(), |Form(params)| params));
    let request = match validate(&oauth, &params).await {
        Ok(request) => request,
        Err(refusal) => return refuse(&oauth, refusal),
    };
    let check = match params.one("code") {
        Some(typed) => oauth.0.sign_in.redeem(typed, Instant::now()).await,
        None => SignInCheck::NoCode,
    };
    if check != SignInCheck::Accepted {
        // One message for every reason: a guesser learns nothing from it.
        let message = "That code is not valid. Get a new one and try again.";
        let response = page(&oauth, &request, StatusCode::FORBIDDEN, Some(message));
        return Outcome::REFUSED.mark(response);
    }

    let AuthorizeParams {
        client_id,
        redirect_uri,
        state,
        code_challenge,
        resource,
        ..
    } = request.params;
    let binding = CodeBinding {
        client_id,
        redirect_uri,
        code_challenge,
        resource,
    };
    match oauth.0.tokens.issue_code(binding, unix_now()).await {
        Ok(code) => {
            let answer = [("code", code.as_str()), ("state", state.as_str())];
            Outcome::ISSUED.mark(redirect_to(&oauth, &request.redirect, &answer))
        }
        Err(_) => Outcome::REFUSED.mark(error_page(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Something went wrong on the laptop.",
        )),
    }
}

async fn validate(oauth: &OAuth, params: &Params) -> Result<ValidRequest, Refusal> {
    let unknown_client = Refusal::Page("This app is not one herdr-parrot accepts.");
    let Some(client_id) = params.one("client_id") else {
        return Err(unknown_client);
    };
    let client = match oauth.0.clients.get(client_id).await {
        Ok(client) => client,
        // The app may be fine, so do not say that it is not accepted.
        Err(CimdError::Busy | CimdError::Unreachable) => {
            return Err(Refusal::Page(
                "herdr-parrot could not check this app right now. Try again in a minute.",
            ));
        }
        Err(_) => return Err(unknown_client),
    };
    let redirect = params
        .one("redirect_uri")
        .and_then(|uri| redirect::check(uri, &client.redirect_uris))
        .ok_or(Refusal::Page(
            "This app asked for the result to go somewhere herdr-parrot does not allow.",
        ))?;

    let state = params.one("state").map(str::to_owned);
    let refuse = |error| Refusal::Redirect {
        to: redirect.clone(),
        error,
        state: state.clone(),
    };
    let required = |name| {
        let value = params.one(name).map(str::to_owned);
        value.ok_or_else(|| refuse("invalid_request"))
    };
    let request = AuthorizeParams {
        response_type: required("response_type")?,
        client_id: client_id.to_owned(),
        redirect_uri: redirect.uri().to_owned(),
        state: required("state")?,
        code_challenge: required("code_challenge")?,
        code_challenge_method: required("code_challenge_method")?,
        resource: required("resource")?,
    };
    if request.response_type != "code" {
        return Err(refuse("unsupported_response_type"));
    }
    if request.code_challenge_method != "S256"
        || !is_challenge(&request.code_challenge)
        || request.resource != oauth.0.identity.resource
    {
        return Err(refuse("invalid_request"));
    }
    let client_host = Url::parse(client_id)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned));
    Ok(ValidRequest {
        client_name: client.client_name.clone(),
        client_host: client_host.unwrap_or_default(),
        redirect,
        params: request,
    })
}

/// An S256 challenge: 32 bytes in base64url without padding.
fn is_challenge(text: &str) -> bool {
    text.len() == 43
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn page(
    oauth: &OAuth,
    request: &ValidRequest,
    status: StatusCode,
    message: Option<&str>,
) -> Response {
    let html = ConsentPage {
        client_name: request.client_name.as_deref(),
        client_host: &request.client_host,
        public_url: &oauth.0.identity.issuer,
        redirect: &request.redirect,
        params: &request.params,
        message,
    }
    .render();
    (status, CONSENT_HEADERS, html).into_response()
}

fn error_page(status: StatusCode, message: &str) -> Response {
    let html = document(&format!("<p role=\"alert\">{}</p>\n", escape(message)));
    (status, CONSENT_HEADERS, html).into_response()
}

fn too_many_requests() -> Response {
    let message = "Too many attempts. Wait 10 minutes and try again.";
    Outcome::RATE_LIMITED.mark(error_page(StatusCode::TOO_MANY_REQUESTS, message))
}

fn refuse(oauth: &OAuth, refusal: Refusal) -> Response {
    Outcome::REFUSED.mark(match refusal {
        Refusal::Page(message) => error_page(StatusCode::BAD_REQUEST, message),
        Refusal::Redirect { to, error, state } => {
            let mut answer = vec![("error", error)];
            answer.extend(state.as_deref().map(|state| ("state", state)));
            redirect_to(oauth, &to, &answer)
        }
    })
}

/// Sends the browser back to the client with `answer` and this server's name,
/// which lets the client notice an answer from the wrong server.
fn redirect_to(oauth: &OAuth, to: &AllowedRedirect, answer: &[(&str, &str)]) -> Response {
    let Ok(mut url) = Url::parse(to.uri()) else {
        return error_page(StatusCode::BAD_REQUEST, "The app's address is not valid.");
    };
    url.query_pairs_mut()
        .extend_pairs(answer)
        .append_pair("iss", &oauth.0.identity.issuer);
    let headers = [
        (header::LOCATION, url.as_str()),
        // The address carries the authorization code.
        (header::CACHE_CONTROL, "no-store"),
    ];
    (StatusCode::FOUND, headers).into_response()
}
