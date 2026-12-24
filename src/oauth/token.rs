//! Token issuance: the authorization-code and refresh-token grants, refresh
//! families and revocation.

use std::{fmt, sync::Arc};

use axum::{
    Form, Json,
    extract::{State, rejection::FormRejection},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Serialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;

use super::{
    OAuth, Outcome, Params,
    access::{ACCESS_TOKEN_TTL, AccessClaims, ServerIdentity, sign},
    authorize::{AuthorizationCodes, CodeBinding},
    random_bytes, random_token, sha256_hex,
    state::{RefreshEntry, StateError, StateStore, TokensFile, load_signing_key, load_tokens},
    to_hex, unix_now,
};

/// Seconds a refresh token stays valid.
pub const REFRESH_TOKEN_TTL: u64 = 30 * 24 * 3600;

/// A request with `grant_type=authorization_code`.
#[derive(Clone)]
pub struct CodeGrant {
    /// Authorization code.
    pub code: String,
    /// Client presenting it.
    pub client_id: String,
    /// Must equal the one the code was sent to.
    pub redirect_uri: String,
    /// Resource the token is for.
    pub resource: String,
    /// PKCE verifier.
    pub code_verifier: String,
}

/// A request with `grant_type=refresh_token`.
#[derive(Clone)]
pub struct RefreshGrant {
    /// Refresh token.
    pub refresh_token: String,
    /// Client presenting it.
    pub client_id: String,
    /// Resource the token is for.
    pub resource: String,
}

/// A successful token response.
#[derive(Serialize)]
pub struct TokenResponse {
    /// Signed access token.
    pub access_token: String,
    /// `Bearer`.
    pub token_type: &'static str,
    /// Lifetime of the access token in seconds.
    pub expires_in: u64,
    /// Single-use refresh token.
    pub refresh_token: String,
}

impl fmt::Debug for TokenResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenResponse").finish_non_exhaustive()
    }
}

/// Why a token request failed. Deliberately coarse: the client learns the
/// registered error code, not which check refused it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GrantError {
    /// Missing or malformed parameter.
    #[error("invalid request")]
    InvalidRequest,
    /// The code or refresh token is not usable.
    #[error("invalid grant")]
    InvalidGrant,
    /// Unknown client, or not the one the grant belongs to.
    #[error("invalid client")]
    InvalidClient,
    /// Neither of the two supported grants.
    #[error("unsupported grant type")]
    UnsupportedGrantType,
    /// The state could not be read or written; not the client's fault.
    #[error("internal error")]
    Internal,
}

impl GrantError {
    /// The OAuth error code, or `None` when the answer is a plain server error.
    #[must_use]
    pub fn code(self) -> Option<&'static str> {
        match self {
            Self::InvalidRequest => Some("invalid_request"),
            Self::InvalidGrant => Some("invalid_grant"),
            Self::InvalidClient => Some("invalid_client"),
            Self::UnsupportedGrantType => Some("unsupported_grant_type"),
            Self::Internal => None,
        }
    }
}

impl From<StateError> for GrantError {
    fn from(error: StateError) -> Self {
        // State errors name files and causes, never their content.
        tracing::error!(error = %error, "OAuth state unavailable");
        Self::Internal
    }
}

impl From<getrandom::Error> for GrantError {
    fn from(error: getrandom::Error) -> Self {
        StateError::from(error).into()
    }
}

/// Issues and revokes tokens. Clones share the same state.
#[derive(Clone)]
pub struct TokenService {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    store: StateStore,
    identity: ServerIdentity,
    codes: AuthorizationCodes,
}

impl TokenService {
    /// Takes over `store`, and with it the exclusive right to write state.
    #[must_use]
    pub fn new(store: StateStore, identity: ServerIdentity) -> Self {
        let inner = Inner {
            store,
            identity,
            codes: AuthorizationCodes::default(),
        };
        Self {
            inner: Arc::new(Mutex::new(inner)),
        }
    }

    /// Creates an authorization code after the user approved the sign-in.
    ///
    /// # Errors
    /// [`GrantError::Internal`] when no random value is available.
    pub async fn issue_code(&self, binding: CodeBinding, now: u64) -> Result<String, GrantError> {
        self.exclusive(move |inner| Ok(inner.codes.issue(binding, now)?))
            .await
    }

    /// Redeems an authorization code for a new refresh family.
    ///
    /// # Errors
    /// See [`GrantError`]. Redeeming a code twice also revokes its family.
    pub async fn exchange_code(
        &self,
        grant: CodeGrant,
        now: u64,
    ) -> Result<TokenResponse, GrantError> {
        self.exclusive(move |inner| inner.exchange_code(&grant, now))
            .await
    }

    /// Exchanges a refresh token for a new pair.
    ///
    /// # Errors
    /// See [`GrantError`]. Presenting an exchanged token before it
    /// expires revokes its family.
    pub async fn refresh(
        &self,
        grant: RefreshGrant,
        now: u64,
    ) -> Result<TokenResponse, GrantError> {
        self.exclusive(move |inner| inner.refresh(&grant, now))
            .await
    }

    /// Logs every client out: refresh tokens, access tokens and codes not yet
    /// redeemed.
    ///
    /// # Errors
    /// [`GrantError::Internal`] when the state could not be written.
    pub async fn revoke_all(&self) -> Result<(), GrantError> {
        self.exclusive(|inner| {
            inner.codes.clear();
            Ok(inner.store.revoke_all()?)
        })
        .await
    }

    /// Runs one read-modify-write with no other in progress. The lock moves
    /// into the blocking task: a client that disconnects drops the calling
    /// future, and the lock must outlive that until the write has landed.
    async fn exclusive<T, F>(&self, work: F) -> Result<T, GrantError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Inner) -> Result<T, GrantError> + Send + 'static,
    {
        let mut inner = Arc::clone(&self.inner).lock_owned().await;
        tokio::task::spawn_blocking(move || work(&mut inner))
            .await
            .unwrap_or(Err(GrantError::Internal))
    }
}

impl Inner {
    fn exchange_code(&mut self, grant: &CodeGrant, now: u64) -> Result<TokenResponse, GrantError> {
        let record = self
            .codes
            .get_mut(&grant.code)
            .ok_or(GrantError::InvalidGrant)?;
        // Before every other check: whoever presents a redeemed code, however
        // badly, shows that it leaked.
        if let Some(family) = record.redeemed_as.clone() {
            self.revoke_family(&family, now)?;
            return Err(GrantError::InvalidGrant);
        }
        if record.expires_at <= now {
            return Err(GrantError::InvalidGrant);
        }
        let bound = &record.binding;
        if bound.client_id != grant.client_id {
            return Err(GrantError::InvalidClient);
        }
        if !is_verifier(&grant.code_verifier) || bound.resource != grant.resource {
            return Err(GrantError::InvalidRequest);
        }
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(grant.code_verifier.as_bytes()));
        let proven: bool = challenge
            .as_bytes()
            .ct_eq(bound.code_challenge.as_bytes())
            .into();
        if !proven || bound.redirect_uri != grant.redirect_uri {
            return Err(GrantError::InvalidGrant);
        }
        let family = to_hex(&random_bytes::<16>()?);
        // Marked before writing: a failed write may still have reached the
        // disk, so the code must not be usable again.
        record.redeemed_as = Some(family.clone());
        let tokens = load_tokens(self.store.dir())?;
        self.issue(tokens, family, &grant.client_id, now)
    }

    fn refresh(&mut self, grant: &RefreshGrant, now: u64) -> Result<TokenResponse, GrantError> {
        let mut tokens = load_tokens(self.store.dir())?;
        // First, so that an expired token gets the same answer whether or not
        // a write has already removed it from the file.
        tokens.drop_expired(now);
        let hash = sha256_hex(&grant.refresh_token);
        let entry = tokens
            .refresh_tokens
            .iter_mut()
            .find(|entry| entry.sha256 == hash)
            .ok_or(GrantError::InvalidGrant)?;
        // Before every other check, as for codes: an exchanged token coming
        // back means two parties hold it.
        if entry.rotated {
            let family = entry.family.clone();
            self.revoke_family(&family, now)?;
            return Err(GrantError::InvalidGrant);
        }
        if entry.client_id != grant.client_id {
            return Err(GrantError::InvalidClient);
        }
        if grant.resource != self.identity.resource {
            return Err(GrantError::InvalidRequest);
        }
        entry.rotated = true;
        let family = entry.family.clone();
        self.issue(tokens, family, &grant.client_id, now)
    }

    /// Adds a refresh token to `tokens`, saves them in one write, and returns
    /// the new pair.
    fn issue(
        &self,
        mut tokens: TokensFile,
        family: String,
        client_id: &str,
        now: u64,
    ) -> Result<TokenResponse, GrantError> {
        let key = load_signing_key(self.store.dir())?;
        let refresh_token = random_token()?;
        // The file is rewritten anyway; without this it would grow for as long
        // as the server runs.
        tokens.drop_expired(now);
        tokens.refresh_tokens.push(RefreshEntry {
            sha256: sha256_hex(&refresh_token),
            family,
            client_id: client_id.to_owned(),
            expires_at: now + REFRESH_TOKEN_TTL,
            rotated: false,
        });
        self.store.save_tokens(&tokens)?;
        Ok(TokenResponse {
            access_token: sign(&key, &AccessClaims::new(&self.identity, client_id, now)),
            token_type: "Bearer",
            expires_in: ACCESS_TOKEN_TTL,
            refresh_token,
        })
    }

    fn revoke_family(&self, family: &str, now: u64) -> Result<(), StateError> {
        let mut tokens = load_tokens(self.store.dir())?;
        tokens.refresh_tokens.retain(|entry| entry.family != family);
        tokens.drop_expired(now);
        self.store.save_tokens(&tokens)
    }
}

/// `POST /token`.
pub(super) async fn endpoint(
    State(oauth): State<OAuth>,
    form: Result<Form<Vec<(String, String)>>, FormRejection>,
) -> Response {
    let result = match form {
        Ok(Form(params)) => grant(&oauth.0.tokens, &Params(params)).await,
        Err(_) => Err(GrantError::InvalidRequest),
    };
    match result {
        Ok(tokens) => Outcome::ISSUED.mark(Json(tokens).into_response()),
        Err(error) => Outcome::REFUSED.mark(match error.code() {
            Some(code) => {
                let body = Json(serde_json::json!({ "error": code }));
                (StatusCode::BAD_REQUEST, body).into_response()
            }
            None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }),
    }
}

async fn grant(tokens: &TokenService, params: &Params) -> Result<TokenResponse, GrantError> {
    let required = |name| {
        let value = params.one(name).map(str::to_owned);
        value.ok_or(GrantError::InvalidRequest)
    };
    match required("grant_type")?.as_str() {
        "authorization_code" => {
            let grant = CodeGrant {
                code: required("code")?,
                client_id: required("client_id")?,
                redirect_uri: required("redirect_uri")?,
                resource: required("resource")?,
                code_verifier: required("code_verifier")?,
            };
            tokens.exchange_code(grant, unix_now()).await
        }
        "refresh_token" => {
            let grant = RefreshGrant {
                refresh_token: required("refresh_token")?,
                client_id: required("client_id")?,
                resource: required("resource")?,
            };
            tokens.refresh(grant, unix_now()).await
        }
        _ => Err(GrantError::UnsupportedGrantType),
    }
}

/// Middleware: keeps every answer of the token endpoint out of caches.
pub(super) async fn no_store(mut response: Response) -> Response {
    let value = HeaderValue::from_static("no-store");
    response.headers_mut().insert(header::CACHE_CONTROL, value);
    response
}

/// PKCE verifier syntax: 43 to 128 unreserved characters.
fn is_verifier(text: &str) -> bool {
    (43..=128).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
}
