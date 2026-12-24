//! The MCP handler: identity, instructions and tools.

pub mod resolve;
mod status;
mod tool;
mod workspace;

use std::time::Duration;

use rmcp::{
    ServerHandler,
    handler::server::router::tool::ToolRouter,
    model::{Implementation, ServerCapabilities, ServerConfig},
    tool_handler,
};

use crate::herdr::HerdrClient;

pub use tool::{ToolError, ToolHerdr, ToolRunner};

/// Sent to every client when it connects.
const INSTRUCTIONS: &str = "\
Herdr Parrot controls coding agents running in the user's Herdr terminal workspaces. \
The user is often speaking, away from the screen: keep replies short and plain, and \
never read out ids, paths or code.
Agents are called by names agreed with the user. When an agent has no agreed name, \
propose one and ask; use it only after the user agrees or gives another. \
Never rename an agent without asking.";

/// The MCP server handler.
#[derive(Debug, Clone)]
pub struct Parrot {
    tools: ToolRunner,
    tool_router: ToolRouter<Self>,
}

impl Parrot {
    /// A handler whose tools reach Herdr through `herdr` and answer within
    /// `tool_deadline`.
    #[must_use]
    pub fn new(herdr: HerdrClient, tool_deadline: Duration) -> Self {
        Self {
            tools: ToolRunner::new(herdr, tool_deadline),
            // Every module's router is added here; the tools of one that is
            // missing are never offered.
            tool_router: Self::status_router() + Self::workspace_router(),
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Parrot {
    // rmcp's default identity is expanded inside the rmcp crate and would
    // report "rmcp" as the server name, so the identity is set from this
    // crate's manifest instead.
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(INSTRUCTIONS)
    }
}
