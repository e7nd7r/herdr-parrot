//! Outermost check: is this request addressed to Parrot, and from an origin
//! Parrot serves?
//!
//! A web page can point its own hostname at 127.0.0.1 and have the user's
//! browser send requests here (DNS rebinding). Such a request still carries the
//! page's hostname in `Host` or `Origin`, so unknown names are turned away
//! before any route or credential is looked at.

use std::sync::Arc;

use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode, Uri, header, uri::Authority},
    middleware::Next,
    response::{IntoResponse, Response},
};

use super::logged;

/// How a client on this machine names it. IPv6 literals carry brackets in both
/// `Host` and `Origin`.
const LOOPBACK: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];

/// The hostnames Parrot answers to, whatever the port.
#[derive(Debug, Clone)]
pub(super) struct AllowedHosts(Arc<[String]>);

impl AllowedHosts {
    /// Loopback plus `public`.
    pub(super) fn new(public: Vec<String>) -> Self {
        let loopback = LOOPBACK.map(str::to_owned);
        Self(loopback.into_iter().chain(public).collect())
    }

    /// The hostnames, for handing to another check.
    pub(super) fn names(&self) -> &[String] {
        &self.0
    }

    fn allows(&self, authority: &Authority) -> bool {
        // `user@host` is never valid here and can disguise the real host.
        !authority.as_str().contains('@')
            && self
                .0
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(authority.host()))
    }

    fn allows_host(&self, uri: &Uri, headers: &HeaderMap) -> bool {
        // An absolute request target names a host too, and it must not differ
        // in standing from the header.
        if uri
            .authority()
            .is_some_and(|authority| !self.allows(authority))
        {
            return false;
        }
        only(headers, header::HOST)
            .and_then(|host| host.parse().ok())
            .is_some_and(|authority| self.allows(&authority))
    }

    fn allows_origin(&self, headers: &HeaderMap) -> bool {
        // Only browsers send `Origin`.
        if !headers.contains_key(header::ORIGIN) {
            return true;
        }
        only(headers, header::ORIGIN)
            .and_then(|origin| origin.parse::<Uri>().ok())
            // `null` and a bare hostname parse, but without a scheme.
            .filter(|origin| origin.scheme().is_some())
            .and_then(|origin| origin.into_parts().authority)
            .is_some_and(|authority| self.allows(&authority))
    }
}

/// The value of a header that must appear exactly once.
fn only(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    match (values.next(), values.next()) {
        (Some(value), None) => value.to_str().ok(),
        _ => None,
    }
}

/// Middleware: `421` for an unknown host, `403` for an unknown origin.
pub(super) async fn check_host_and_origin(
    State(allowed): State<AllowedHosts>,
    request: Request,
    next: Next,
) -> Response {
    let status = if !allowed.allows_host(request.uri(), request.headers()) {
        StatusCode::MISDIRECTED_REQUEST
    } else if !allowed.allows_origin(request.headers()) {
        StatusCode::FORBIDDEN
    } else {
        return next.run(request).await;
    };
    // The request log sits behind this check. The host is shown because a
    // tunnel missing from the configuration looks like a broken tunnel.
    let host = request.headers().get(header::HOST);
    tracing::warn!(
        method = %logged(request.method().as_str().as_bytes()),
        path = %logged(request.uri().path().as_bytes()),
        status = status.as_u16(),
        host = host.map(|host| tracing::field::display(logged(host.as_bytes()))),
        "request rejected: unknown host or origin"
    );
    status.into_response()
}
