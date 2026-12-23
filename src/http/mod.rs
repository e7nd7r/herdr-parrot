//! The HTTP endpoint: host guard, request log, then either the OAuth routes or
//! authentication and MCP.

mod auth;
mod guard;

use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Context;
use axum::{Router, extract::Request, middleware, middleware::Next, response::Response};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use tokio::net::TcpListener;

use crate::{
    Parrot,
    config::{ConfigDir, ConfigError, Settings},
    control::ControlSocket,
    herdr::HerdrClient,
    oauth::{
        OAuth, Outcome,
        access::ServerIdentity,
        cimd::ClientDocuments,
        state::{self, StateStore},
        unix_now,
    },
};
use guard::AllowedHosts;

/// Checks the configuration, then serves until Ctrl-C.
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

    let max_reply_bytes = u64::from(settings.herdr_max_reply_mb) * 1024 * 1024;
    let herdr = HerdrClient::from_env().with_max_reply_bytes(max_reply_bytes);
    let app = router(oauth.clone(), &settings, herdr)?;

    let listener = TcpListener::bind(settings.listen)
        .await
        .with_context(|| format!("cannot listen on {}", settings.listen))?;
    tracing::info!("listening on http://{}", listener.local_addr()?);
    let app = app.into_make_service_with_connect_info::<SocketAddr>();
    // Dropping the losing branch closes and removes the control socket.
    tokio::select! {
        served = axum::serve(listener, app).with_graceful_shutdown(interrupted()) => served?,
        () = control.run(oauth) => {}
    }
    Ok(())
}

/// The whole endpoint. Serve it with the peer's address as connection info,
/// which the sign-in limit needs.
///
/// # Errors
///
/// When a configured public host is not a hostname.
pub fn router(
    oauth: OAuth,
    settings: &Settings,
    herdr: HerdrClient,
) -> Result<Router, ConfigError> {
    let allowed = AllowedHosts::new(settings.public_hosts()?);
    let parrot = Parrot::new(herdr, Duration::from_secs(settings.tool_deadline_secs));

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
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let response = next.run(request).await;
    tracing::info!(
        %method,
        path,
        status = response.status().as_u16(),
        duration_ms = started.elapsed().as_millis(),
        outcome = response.extensions().get::<Outcome>().map(|outcome| outcome.0),
        "request"
    );
    response
}

async fn interrupted() {
    if let Err(e) = tokio::signal::ctrl_c().await {
        // Returning would stop the server; without the handler, Ctrl-C still
        // ends the process the default way.
        tracing::error!("cannot listen for Ctrl-C: {e}");
        std::future::pending::<()>().await;
    }
}
