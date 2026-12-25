//! The HTTP endpoint: host guard, request log, then either the OAuth routes or
//! authentication and MCP.

mod auth;
mod guard;
mod headers;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Context;
use axum::{Router, extract::Request, middleware, middleware::Next, response::Response};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
    sync::oneshot,
    time::sleep,
};

use crate::{
    Parrot,
    config::{ConfigDir, ConfigError, Settings},
    control::ControlSocket,
    herdr::HerdrClient,
    mcp::CREATE_MIN_DEADLINE,
    oauth::{
        OAuth, Outcome,
        access::ServerIdentity,
        cimd::ClientDocuments,
        state::{self, StateStore},
        unix_now,
    },
};
use guard::AllowedHosts;
use headers::{Peer, TimedListener, track_requests};

/// Longest text from a request shown in the log, in characters.
const MAX_LOGGED: usize = 200;
/// Longest a client may take to send a request's headers.
const HEADER_LIMIT: Duration = Duration::from_secs(10);
/// Longest wait for requests in flight once told to stop. Must stay below the
/// `ExitTimeOut` in the `LaunchAgent`, or launchd kills the process first.
const DRAIN_LIMIT: Duration = Duration::from_secs(5);

/// Checks the configuration, then serves until Ctrl-C or SIGTERM. Requests in
/// flight then get [`DRAIN_LIMIT`] to finish.
///
/// # Errors
///
/// When the configuration is unsafe or unusable, or the address is taken.
pub async fn serve(config: ConfigDir) -> anyhow::Result<()> {
    let folder = config.path();
    state::check_startup(folder)?;
    let settings = config.load_settings()?;
    let identity = ServerIdentity::from_public_url(&settings.public_origin()?);
    let store = StateStore::open(folder)?;
    let pruned = store.prune(unix_now())?;
    tracing::debug!(pruned, "expired refresh tokens dropped");
    let clients = ClientDocuments::new(settings.oauth_client_hosts.clone())?;
    let control = ControlSocket::bind(folder)?;
    let oauth = OAuth::new(store, identity, clients);

    if settings.tool_deadline_secs < CREATE_MIN_DEADLINE.as_secs() {
        tracing::warn!(
            "tool_deadline_secs is {}, but create gets {CREATE_MIN_DEADLINE:?}: with less it could \
             lose track of what it made",
            settings.tool_deadline_secs
        );
    }

    let max_reply_bytes = u64::from(settings.herdr_max_reply_mb) * 1024 * 1024;
    let herdr = HerdrClient::from_env().with_max_reply_bytes(max_reply_bytes);
    let app = router(oauth.clone(), &settings, herdr)?;

    let listener = TcpListener::bind(settings.listen)
        .await
        .with_context(|| format!("cannot listen on {}", settings.listen))?;
    tracing::info!("listening on http://{}", listener.local_addr()?);
    let listener = TimedListener {
        listener,
        limit: HEADER_LIMIT,
    };
    let app = app
        .layer(middleware::from_fn(track_requests))
        .into_make_service_with_connect_info::<Peer>();
    let (stopping, drain_started) = oneshot::channel();
    let stop = async {
        told_to_stop().await;
        let _ = stopping.send(());
    };
    // Dropping the losing branches closes and removes the control socket.
    tokio::select! {
        served = axum::serve(listener, app).with_graceful_shutdown(stop) => served?,
        () = control.run(oauth) => {}
        () = overdue(drain_started) => {
            tracing::warn!("stopping with requests unfinished after {DRAIN_LIMIT:?}");
        }
    }
    Ok(())
}

/// The whole endpoint. Serve it with the peer's address as connection info,
/// which the sign-in limit needs.
///
/// # Errors
///
/// When a configured public host is not a hostname, or a folder not a folder.
pub fn router(
    oauth: OAuth,
    settings: &Settings,
    herdr: HerdrClient,
) -> Result<Router, ConfigError> {
    let allowed = AllowedHosts::new(settings.public_hosts()?);
    let parrot = Parrot::with_policy(
        herdr,
        Duration::from_secs(settings.tool_deadline_secs),
        settings.workspace_policy()?,
    );

    // Without sessions a restart never strands a client. The host list repeats
    // the guard's as a second line of defence.
    let mcp_config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_allowed_hosts(allowed.names());
    let mcp = StreamableHttpService::new(
        move || Ok(parrot.clone()),
        Arc::new(LocalSessionManager::default()),
        mcp_config,
    );

    // The last layer added runs first.
    Ok(Router::new()
        .route_service("/mcp", mcp)
        .route_layer(middleware::from_fn_with_state(
            oauth.clone(),
            auth::require_token,
        ))
        // Merged after the authentication layer, which covers only the routes
        // before it: signing in cannot require a token.
        .merge(oauth.routes())
        .layer(middleware::from_fn(log_request))
        .layer(middleware::from_fn_with_state(
            allowed,
            guard::check_host_and_origin,
        )))
}

/// One line per request. Headers, bodies and the query string stay out of it:
/// they can carry credentials.
async fn log_request(request: Request, next: Next) -> Response {
    let started = Instant::now();
    let method = logged(request.method().as_str().as_bytes());
    let path = logged(request.uri().path().as_bytes());
    let response = next.run(request).await;
    tracing::info!(
        %method,
        %path,
        status = response.status().as_u16(),
        duration_ms = started.elapsed().as_millis(),
        outcome = response.extensions().get::<Outcome>().map(|outcome| outcome.0),
        "request"
    );
    response
}

/// Text from a request as the log shows it: quoted, and cut after
/// [`MAX_LOGGED`] characters. Strangers choose it, so without a limit they could
/// flush everything else out of the log with few requests. The cut comes after
/// escaping, which makes some bytes four times as long.
fn logged(text: &[u8]) -> String {
    let mut escaped = text.escape_ascii().map(char::from);
    let mut shown: String = escaped.by_ref().take(MAX_LOGGED).collect();
    if escaped.next().is_some() {
        shown += "...[cut]";
    }
    format!("\"{shown}\"")
}

/// Ends [`DRAIN_LIMIT`] after `drain_started`.
async fn overdue(drain_started: oneshot::Receiver<()>) {
    if drain_started.await.is_err() {
        // The server ended by itself, which another branch reports.
        std::future::pending::<()>().await;
    }
    sleep(DRAIN_LIMIT).await;
}

/// Ends on Ctrl-C, or on SIGTERM, which is how service managers stop a process.
async fn told_to_stop() {
    tokio::select! {
        () = received(SignalKind::interrupt()) => {}
        () = received(SignalKind::terminate()) => {}
    }
}

async fn received(kind: SignalKind) {
    match signal(kind) {
        Ok(mut signals) => {
            signals.recv().await;
        }
        Err(e) => {
            // Returning would stop the server; without the handler, the signal
            // still ends the process the default way.
            tracing::error!("cannot listen for signal {}: {e}", kind.as_raw_value());
            std::future::pending::<()>().await;
        }
    }
}
