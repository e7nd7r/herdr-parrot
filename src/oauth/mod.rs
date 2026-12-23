//! Built-in OAuth 2.1 authorization server: public clients identified by a
//! Client ID Metadata Document, sign-in approved at the laptop.

pub mod access;
pub mod authorize;
pub mod cimd;
mod metadata;
pub mod redirect;
pub mod state;
pub mod token;

use std::{
    fmt::Write as _,
    path::PathBuf,
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Router,
    extract::DefaultBodyLimit,
    middleware,
    response::Response,
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};

use access::ServerIdentity;
use authorize::{MAX_APPROVALS, MAX_PAGES, RateLimiter, SignInCode};
use cimd::ClientDocuments;
use state::StateStore;
use token::{GrantError, TokenService};

/// Largest form accepted by an endpoint that anyone can reach.
const MAX_FORM: usize = 64 * 1024;

/// The authorization server. Clones share the same state.
#[derive(Clone)]
pub struct OAuth(Arc<Shared>);

struct Shared {
    identity: ServerIdentity,
    state_dir: PathBuf,
    clients: ClientDocuments,
    tokens: TokenService,
    sign_in: SignInCode,
    approvals: RateLimiter,
    pages: RateLimiter,
}

impl OAuth {
    /// Takes over `store`, and with it the exclusive right to write state.
    #[must_use]
    pub fn new(store: StateStore, identity: ServerIdentity, clients: ClientDocuments) -> Self {
        Self(Arc::new(Shared {
            state_dir: store.dir().to_owned(),
            tokens: TokenService::new(store, identity.clone()),
            identity,
            clients,
            sign_in: SignInCode::default(),
            approvals: RateLimiter::new(MAX_APPROVALS),
            pages: RateLimiter::new(MAX_PAGES),
        }))
    }

    /// A new sign-in code, replacing any earlier one.
    ///
    /// # Errors
    /// When the operating system's random source fails.
    pub async fn new_sign_in_code(&self) -> Result<String, getrandom::Error> {
        self.0.sign_in.issue(Instant::now()).await
    }

    /// Signs every client out and forgets sign-ins in progress.
    ///
    /// # Errors
    /// [`GrantError::Internal`] when the state could not be written.
    pub async fn revoke_all(&self) -> Result<(), GrantError> {
        self.0.sign_in.clear().await;
        self.0.tokens.revoke_all().await
    }

    /// Whether `token` is an access token valid right now. The key is read
    /// every time, so a revocation applies to the next request, and an empty or
    /// unreadable key refuses everyone.
    pub(crate) async fn accepts(&self, token: &str) -> bool {
        let key = match state::read_signing_key(&self.0.state_dir).await {
            Ok(key) => key,
            Err(error) => {
                tracing::error!(%error, "refusing every request: no usable signing key");
                return false;
            }
        };
        access::verify(&key, token, &self.0.identity, unix_now())
            .inspect_err(|error| tracing::debug!(%error, "access token refused"))
            .is_ok()
    }

    /// `WWW-Authenticate` value that tells a client where to start signing in.
    pub(crate) fn challenge(&self) -> String {
        let issuer = &self.0.identity.issuer;
        format!(
            "Bearer resource_metadata=\"{issuer}{}\"",
            metadata::RESOURCE_PATH
        )
    }

    /// The endpoints a client needs to sign in. None requires a token.
    pub(crate) fn routes(self) -> Router {
        Router::new()
            .route(metadata::RESOURCE_PATH, get(metadata::protected_resource))
            .route(
                metadata::RESOURCE_ROOT_PATH,
                get(metadata::protected_resource),
            )
            .route(metadata::SERVER_PATH, get(metadata::authorization_server))
            .route("/authorize", get(authorize::show).post(authorize::approve))
            .route(
                "/token",
                post(token::endpoint).layer(middleware::map_response(token::no_store)),
            )
            .layer(DefaultBodyLimit::max(MAX_FORM))
            .with_state(self)
    }
}

/// How an OAuth request ended, for the request log.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Outcome(pub(crate) &'static str);

impl Outcome {
    const ISSUED: Self = Self("issued");
    const REFUSED: Self = Self("refused");
    const RATE_LIMITED: Self = Self("rate-limited");

    fn mark(self, mut response: Response) -> Response {
        response.extensions_mut().insert(self);
        response
    }
}

/// Decoded query or form parameters.
struct Params(Vec<(String, String)>);

impl Params {
    /// The value of `name`, unless it is missing, empty or repeated: OAuth
    /// treats the first two alike and forbids the last.
    fn one(&self, name: &str) -> Option<&str> {
        let mut values = self.0.iter().filter(|(n, _)| n == name);
        match (values.next(), values.next()) {
            (Some((_, value)), None) if !value.is_empty() => Some(value),
            _ => None,
        }
    }
}

/// Seconds since the Unix epoch.
#[must_use]
pub fn unix_now() -> u64 {
    // Before 1970 every token counts as issued in the future, so none is valid.
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// Lowercase hex of `bytes`.
fn to_hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            // Writing to a String cannot fail.
            let _ = write!(out, "{byte:02x}");
            out
        })
}

/// Whether `text` is exactly `len` lowercase hex digits.
fn is_lower_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Hash under which refresh tokens and authorization codes are looked up, so
/// the values themselves are never kept.
fn sha256_hex(text: &str) -> String {
    to_hex(&Sha256::digest(text.as_bytes()))
}

/// `N` bytes from the operating system's random source.
fn random_bytes<const N: usize>() -> Result<[u8; N], getrandom::Error> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes)?;
    Ok(bytes)
}

/// An unguessable 256-bit value, for refresh tokens and authorization codes.
fn random_token() -> Result<String, getrandom::Error> {
    Ok(URL_SAFE_NO_PAD.encode(random_bytes::<32>()?))
}
