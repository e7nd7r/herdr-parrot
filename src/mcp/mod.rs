//! The MCP handler: identity, instructions and tools.

mod status;

use std::time::{Duration, Instant};

use rmcp::{
    ServerHandler,
    model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
};
use tokio::time::timeout;

use crate::{
    herdr::{HerdrClient, HerdrError},
    speech,
};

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
    herdr: HerdrClient,
    tool_deadline: Duration,
}

#[tool_router]
impl Parrot {
    /// A handler whose tools reach Herdr through `herdr` and answer within
    /// `tool_deadline`.
    #[must_use]
    pub fn new(herdr: HerdrClient, tool_deadline: Duration) -> Self {
        Self {
            herdr,
            tool_deadline,
        }
    }

    /// Reports whether Herdr is reachable and compatible.
    #[tool(
        description = "Check that Herdr is reachable, and how many agents it has",
        annotations(read_only_hint = true)
    )]
    async fn parrot_status(&self) -> CallToolResult {
        run_tool(
            "parrot_status",
            self.tool_deadline,
            &self.herdr,
            status::status,
        )
        .await
    }
}

#[tool_handler]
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

/// Runs one tool within `deadline`, logs its outcome and words the result.
///
/// The body makes read-only calls with [`HerdrClient::call`] and calls that
/// change something with [`HerdrClient::command`]. Once a command may have
/// reached Herdr, an unknown outcome is reported as unconfirmed instead of
/// failed, so that nobody retries and does it twice.
pub async fn run_tool<F>(
    name: &'static str,
    deadline: Duration,
    herdr: &HerdrClient,
    body: impl FnOnce(HerdrClient) -> F,
) -> CallToolResult
where
    F: Future<Output = Result<String, HerdrError>>,
{
    let started = Instant::now();
    let herdr = herdr.for_one_tool();
    let result = timeout(deadline, body(herdr.clone())).await;

    let say = |sentence: &str| vec![ContentBlock::text(sentence)];
    let (outcome, reply) = match result {
        Ok(Ok(sentence)) => ("ok", CallToolResult::success(say(&sentence))),
        Ok(Err(error)) => {
            tracing::warn!(tool = name, %error, "Herdr call failed");
            let is_definite = match error {
                HerdrError::NotRunning
                | HerdrError::Remote { .. }
                | HerdrError::UnsupportedProtocol { .. } => true,
                HerdrError::Timeout | HerdrError::Io(_) | HerdrError::Malformed(_) => false,
            };
            if herdr.command_started() && !is_definite {
                (
                    "unconfirmed",
                    CallToolResult::success(say(speech::UNCONFIRMED)),
                )
            } else {
                ("error", error.into())
            }
        }
        Err(_) if herdr.command_started() => (
            "unconfirmed",
            CallToolResult::success(say(speech::UNCONFIRMED)),
        ),
        Err(_) => ("deadline", CallToolResult::error(say(speech::TOO_LONG))),
    };
    tracing::info!(
        tool = name,
        outcome,
        duration_ms = started.elapsed().as_millis(),
        "tool call"
    );
    reply
}
