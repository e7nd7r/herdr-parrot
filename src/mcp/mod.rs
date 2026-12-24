//! The MCP handler: identity, instructions and tools.

pub mod resolve;
mod status;
mod tool;
mod workspace;

use std::{sync::Arc, time::Duration};

use rmcp::{
    ServerHandler,
    handler::server::router::tool::ToolRouter,
    model::{Implementation, ServerCapabilities, ServerConfig},
    tool_handler,
};

use crate::herdr::HerdrClient;

pub use tool::{ToolError, ToolHerdr, ToolRunner};
pub use workspace::WorkspacePolicy;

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
    #[expect(dead_code, reason = "read by the workspace tools once they check folders and the pane cap")]
    policy: Arc<WorkspacePolicy>,
    tool_router: ToolRouter<Self>,
}

impl Parrot {
    /// A handler whose tools reach Herdr through `herdr` and answer within
    /// `tool_deadline`.
    #[must_use]
    pub fn new(herdr: HerdrClient, tool_deadline: Duration) -> Self {
        Self::with_policy(herdr, tool_deadline, WorkspacePolicy::default())
    }

    /// As [`new`](Self::new), with the workspace tools limited by `policy`.
    #[must_use]
    pub fn with_policy(
        herdr: HerdrClient,
        tool_deadline: Duration,
        policy: WorkspacePolicy,
    ) -> Self {
        Self {
            tools: ToolRunner::new(herdr, tool_deadline),
            policy: Arc::new(policy),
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
