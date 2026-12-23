//! Stateless access tokens:
//! `base64url(payload) "." base64url(HMAC-SHA256(key, base64url(payload)))`.

use std::fmt;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use super::{is_lower_hex, random_bytes, to_hex};

/// Seconds an access token stays valid.
pub const ACCESS_TOKEN_TTL: u64 = 3600;

/// Longest token looked at; bounds the work an unauthenticated caller can cause.
const MAX_TOKEN_LEN: usize = 4096;

/// HMAC key for access tokens.
// `PartialEq` is not constant time; tokens are compared with `verify_slice`,
// never by comparing keys.
#[derive(Clone, PartialEq, Eq)]
pub struct SigningKey([u8; 32]);

impl SigningKey {
    /// A new random key.
    ///
    /// # Errors
    /// When the operating system's random source fails.
    pub fn generate() -> Result<Self, getrandom::Error> {
        random_bytes().map(Self)
    }

    /// Parses exactly 64 lowercase hex digits.
    #[must_use]
    pub fn from_hex(text: &str) -> Option<Self> {
        if !is_lower_hex(text, 64) {
            return None;
        }
        let mut key = [0; 32];
        for (byte, digits) in key.iter_mut().zip(text.as_bytes().chunks_exact(2)) {
            *byte = u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?;
        }
        Some(Self(key))
    }

    pub(super) fn to_hex(&self) -> String {
        to_hex(&self.0)
    }

    fn mac(&self, payload: &str) -> Hmac<Sha256> {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&self.0).expect("HMAC accepts keys of any length");
        mac.update(payload.as_bytes());
        mac
    }
}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SigningKey(..)")
    }
}

/// Who issues tokens and what they are for. Always built from the configured
/// public URL, never from a request's `Host`, which the caller controls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerIdentity {
    /// The issuer: the public URL itself.
    pub issuer: String,
    /// The protected resource: the MCP endpoint under the public URL.
    pub resource: String,
}

impl ServerIdentity {
    /// `public_url` must be a bare origin in normal form, without a trailing slash.
    #[must_use]
    pub fn from_public_url(public_url: &str) -> Self {
        Self {
            issuer: public_url.to_owned(),
            resource: format!("{public_url}/mcp"),
        }
    }
}

/// Signed content of an access token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessClaims {
    /// Issuer.
    pub iss: String,
    /// Audience: the resource the token is valid for.
    pub aud: String,
    /// Client the token was issued to.
    pub client_id: String,
    /// Issue time, Unix seconds.
    pub iat: u64,
    /// Expiry, Unix seconds.
    pub exp: u64,
}

impl AccessClaims {
    /// Claims for a token issued now.
    #[must_use]
    pub fn new(identity: &ServerIdentity, client_id: &str, now: u64) -> Self {
        Self {
            iss: identity.issuer.clone(),
            aud: identity.resource.clone(),
            client_id: client_id.to_owned(),
            iat: now,
            exp: now + ACCESS_TOKEN_TTL,
        }
    }
}

/// Why an access token was refused. For logs and tests; a client only learns
/// that the token is not valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AccessError {
    /// Longer than any token this server issues.
    #[error("token too large")]
    TooLarge,
    /// Not `part.part`, or a signed payload that is not valid claims.
    #[error("malformed token")]
    Malformed,
    /// Not signed with the current key.
    #[error("bad signature")]
    BadSignature,
    /// Issued under another public URL.
    #[error("wrong issuer")]
    WrongIssuer,
    /// Issued for another resource.
    #[error("wrong audience")]
    WrongAudience,
    /// Past its expiry.
    #[error("expired")]
    Expired,
    /// Issued later than now.
    #[error("issued in the future")]
    IssuedInFuture,
}

/// Signs `claims` into a token.
#[must_use]
pub fn sign(key: &SigningKey, claims: &AccessClaims) -> String {
    let json = serde_json::json!(claims).to_string();
    let payload = URL_SAFE_NO_PAD.encode(json);
    let mac = URL_SAFE_NO_PAD.encode(key.mac(&payload).finalize().into_bytes());
    format!("{payload}.{mac}")
}

/// Checks a presented token against the current key, identity and time.
///
/// # Errors
/// The first check that fails. The signature is checked over the received
/// bytes before anything in the payload is decoded, so unsigned input never
/// reaches a parser.
pub fn verify(
    key: &SigningKey,
    token: &str,
    identity: &ServerIdentity,
    now: u64,
) -> Result<AccessClaims, AccessError> {
    if token.len() > MAX_TOKEN_LEN {
        return Err(AccessError::TooLarge);
    }
    let (payload, mac) = token.split_once('.').ok_or(AccessError::Malformed)?;
    if payload.is_empty() || mac.is_empty() || mac.contains('.') {
        return Err(AccessError::Malformed);
    }
    let mac = URL_SAFE_NO_PAD
        .decode(mac)
        .map_err(|_| AccessError::BadSignature)?;
    key.mac(payload)
        .verify_slice(&mac)
        .map_err(|_| AccessError::BadSignature)?;

    let json = URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|_| AccessError::Malformed)?;
    let claims: AccessClaims = serde_json::from_slice(&json).map_err(|_| AccessError::Malformed)?;
    if claims.iss != identity.issuer {
        return Err(AccessError::WrongIssuer);
    }
    if claims.aud != identity.resource {
        return Err(AccessError::WrongAudience);
    }
    // One process issues and verifies, so there is no clock skew to allow for.
    if claims.iat > now {
        return Err(AccessError::IssuedInFuture);
    }
    if claims.exp <= now {
        return Err(AccessError::Expired);
    }
    Ok(claims)
}
