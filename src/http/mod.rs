//! The HTTP endpoint: host guard, request log, authentication, then MCP.

mod auth;
mod guard;

use std::{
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
    herdr::HerdrClient,
};
use guard::AllowedHosts;

/// Checks the configuration, then serves until Ctrl-C.
///
/// # Errors
///
/// When the configuration is unsafe or unusable, or the address is taken.
pub async fn serve(config: ConfigDir) -> anyhow::Result<()> {
    config.check_credentials()?;
    let settings = config.load_settings()?;
    for warning in settings.warnings() {
        tracing::warn!("{warning}");
    }

    let max_reply_bytes = u64::from(settings.herdr_max_reply_mb) * 1024 * 1024;
    let herdr = HerdrClient::from_env().with_max_reply_bytes(max_reply_bytes);
    let app = router(config, &settings, herdr)?;

    let listener = TcpListener::bind(settings.listen)
        .await
        .with_context(|| format!("cannot listen on {}", settings.listen))?;
    tracing::info!("listening on http://{}", listener.local_addr()?);
    axum::serve(listener, app)
        .with_graceful_shutdown(interrupted())
        .await?;
    Ok(())
}

/// The whole endpoint, ready to serve.
///
/// # Errors
///
/// When a configured public host is not a hostname.
pub fn router(
    config: ConfigDir,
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
        .route_layer(middleware::from_fn_with_state(config, auth::require_token))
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
