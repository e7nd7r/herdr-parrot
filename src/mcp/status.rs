//! `parrot_status`: is Herdr there, and can Parrot work with it?

use serde::Deserialize;
use serde::de::IgnoredAny;

use super::{ToolError, ToolHerdr};
use crate::herdr::{HerdrError, MIN_PROTOCOL};

#[derive(Deserialize)]
struct AgentList {
    // Only the count is spoken, so the agents' fields are left undecoded and
    // cannot break the diagnostic when they change between Herdr versions.
    agents: Vec<IgnoredAny>,
}

pub(super) async fn status(herdr: ToolHerdr) -> Result<String, ToolError> {
    let info = herdr.ping().await?;
    if info.protocol < MIN_PROTOCOL {
        return Err(HerdrError::UnsupportedProtocol {
            found: info.protocol,
        }
        .into());
    }
    let AgentList { agents } = herdr.call("agent.list", serde_json::json!({})).await?;
    let agents = match agents.len() {
        0 => "no agents".to_owned(),
        1 => "1 agent".to_owned(),
        n => format!("{n} agents"),
    };
    Ok(format!(
        "Herdr {} is reachable on protocol {}, with {agents}.",
        info.version, info.protocol
    ))
}
