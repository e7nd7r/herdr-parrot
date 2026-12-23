//! Bearer-token authentication.
//!
//! [`require_token`] is the only thing the router knows about, and
//! [`is_authorized`] is the only place that decides, so another scheme can
//! replace either without touching the routes.

use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::config::ConfigDir;

/// Middleware: passes a request on only if it carries the current token.
pub(super) async fn require_token(
    State(config): State<ConfigDir>,
    request: Request,
    next: Next,
) -> Response {
    if is_authorized(&config, request.headers()).await {
        return next.run(request).await;
    }
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer")],
        "unauthorized",
    )
        .into_response()
}

/// Whether `headers` carry the token stored in `credentials` right now.
///
/// The file is read every time, so a rotation applies to the next request, and
/// an empty or unreadable file refuses everyone.
async fn is_authorized(config: &ConfigDir, headers: &HeaderMap) -> bool {
    let Some(presented) = bearer(headers) else {
        return false;
    };
    match config.read_token().await {
        Ok(token) => token.matches(presented),
        Err(error) => {
            tracing::error!(%error, "refusing every request: no usable token");
            false
        }
    }
}

/// The token of a single, well-formed `Authorization: Bearer` header.
fn bearer(headers: &HeaderMap) -> Option<&[u8]> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return None;
    };
    let (scheme, token) = value.as_bytes().split_at_checked("Bearer ".len())?;
    (scheme.eq_ignore_ascii_case(b"Bearer ") && !token.is_empty()).then_some(token)
}
