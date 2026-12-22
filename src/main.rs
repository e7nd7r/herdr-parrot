//! Binary entry point: serves the Herdr MCP server over stdio.

use anyhow::Result;
use herdr_parrot::Parrot;
use rmcp::{ServiceExt, transport::stdio};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    // stdout carries the MCP protocol stream, so logs must go to stderr.
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    let service = Parrot.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
