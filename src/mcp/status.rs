//! `parrot_status`: is Herdr there, and can Parrot work with it?

use rmcp::{model::CallToolResult, tool, tool_router};
use serde::Deserialize;
use serde::de::IgnoredAny;

use super::{Done, Parrot, Tool, ToolError, ToolHerdr};
use crate::{
    herdr::{HerdrError, MIN_PROTOCOL},
    speech,
};

#[tool_router(router = status_router, vis = "pub(super)")]
impl Parrot {
    /// Reports whether Herdr is reachable and compatible.
    #[tool(
        description = "Check that Herdr is reachable, and how many agents it has",
        annotations(read_only_hint = true)
    )]
    async fn parrot_status(&self) -> CallToolResult {
        self.tools.run(Status).await
    }
}

#[derive(Deserialize)]
struct AgentList {
    // Only the count is spoken, so the agents' fields are left undecoded and
    // cannot break the diagnostic when they change between Herdr versions.
    agents: Vec<IgnoredAny>,
}

struct Status;

impl Tool for Status {
    const NAME: &'static str = "parrot_status";

    type Request = ();

    fn check(&self) -> Result<(), ToolError> {
        Ok(())
    }

    async fn run(self, (): (), herdr: ToolHerdr) -> Result<Done, ToolError> {
        let info = herdr.ping().await?;
        if info.protocol < MIN_PROTOCOL {
            return Err(HerdrError::UnsupportedProtocol {
                found: info.protocol,
            }
            .into());
        }
        let AgentList { agents } = herdr.call("agent.list", serde_json::json!({})).await?;
        Ok(speech::reachable(&info, agents.len()).into())
    }
}
