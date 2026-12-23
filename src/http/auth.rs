//! Bearer-token authentication of `/mcp`.
//!
//! [`require_token`] is the only thing the router knows about, and
//! [`is_authorized`] is the only place that decides.

use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::oauth::OAuth;

/// Middleware: passes a request on only if it carries a valid access token.
/// Everyone else is told where to sign in.
pub(super) async fn require_token(
    State(oauth): State<OAuth>,
    request: Request,
    next: Next,
) -> Response {
    if is_authorized(&oauth, request.headers()).await {
        return next.run(request).await;
    }
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, oauth.challenge())],
        "unauthorized",
    )
        .into_response()
}

async fn is_authorized(oauth: &OAuth, headers: &HeaderMap) -> bool {
    match bearer(headers) {
        Some(token) => oauth.accepts(token).await,
        None => false,
    }
}

/// The token of a single, well-formed `Authorization: Bearer` header.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return None;
    };
    let (scheme, token) = value.to_str().ok()?.split_at_checked("Bearer ".len())?;
    (scheme.eq_ignore_ascii_case("Bearer ") && !token.is_empty()).then_some(token)
}
