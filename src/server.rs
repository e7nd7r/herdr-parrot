//! MCP tool surface exposed by the server.

use rmcp::{
    ServerHandler,
    handler::server::wrapper::Parameters,
    model::{Implementation, ServerCapabilities, ServerConfig},
    schemars::JsonSchema,
    tool, tool_handler, tool_router,
};
use serde::Deserialize;

/// Input for the `echo` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct EchoParams {
    /// Text to send back unchanged.
    pub text: String,
}

/// The MCP server handler.
#[derive(Debug, Clone, Default)]
pub struct Parrot;

#[tool_router]
impl Parrot {
    /// Returns the input text verbatim; lets a client confirm the server is
    /// reachable and that tool calls round-trip correctly.
    // The tool router dispatches every tool as a method, so `&self` is
    // required even when the tool holds no state.
    #[allow(clippy::unused_self)]
    #[tool(description = "Echo the given text back unchanged")]
    fn echo(&self, Parameters(EchoParams { text }): Parameters<EchoParams>) -> String {
        text
    }
}

#[tool_handler]
impl ServerHandler for Parrot {
    // rmcp's default identity is expanded inside the rmcp crate and would
    // report "rmcp" as the server name, so the identity is set from this
    // crate's manifest instead.
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")),
        )
    }
}
