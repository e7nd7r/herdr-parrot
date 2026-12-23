//! Binary entry point: serves the Herdr MCP server over stdio.
#![forbid(unsafe_code)]

use anyhow::Result;
use herdr_parrot::Parrot;
use rmcp::{ServiceExt, transport::stdio};
use tracing_subscriber::{EnvFilter, filter::LevelFilter};

#[tokio::main]
async fn main() -> Result<()> {
    // With RUST_LOG unset, EnvFilter alone would show errors only; default to
    // info so normal operation is visible.
    let filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .from_env_lossy();

    // stdout carries the MCP protocol stream, so logs must go to stderr.
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    let service = Parrot.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
