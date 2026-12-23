//! The HTTP endpoint.

use anyhow::Context;
use axum::Router;
use tokio::net::TcpListener;

use crate::config::ConfigDir;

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

    let listener = TcpListener::bind(settings.listen)
        .await
        .with_context(|| format!("cannot listen on {}", settings.listen))?;
    tracing::info!("listening on http://{}", listener.local_addr()?);
    axum::serve(listener, Router::new())
        .with_graceful_shutdown(interrupted())
        .await?;
    Ok(())
}

async fn interrupted() {
    if let Err(e) = tokio::signal::ctrl_c().await {
        // Returning would stop the server; without the handler, Ctrl-C still
        // ends the process the default way.
        tracing::error!("cannot listen for Ctrl-C: {e}");
        std::future::pending::<()>().await;
    }
}
