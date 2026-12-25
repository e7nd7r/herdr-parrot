//! The tools that organize Herdr's workspaces, tabs, panes and agents.

mod create;
mod create_request;
mod folder;
mod input;
mod list;
mod policy;
mod rename;
mod shared;
mod switch_to;

use std::sync::Arc;

use rmcp::{handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router};

use super::Parrot;
use create::Create;
pub(crate) use create::MIN_DEADLINE as CREATE_MIN_DEADLINE;
use create_request::CreateInput;
use list::ListInput;
pub use policy::WorkspacePolicy;
pub(crate) use policy::expand_home;
use rename::RenameInput;
use switch_to::SwitchToInput;

#[tool_router(router = workspace_router, vis = "pub(super)")]
impl Parrot {
    /// Lists what is open in Herdr.
    #[tool(
        description = "List Herdr's workspaces, tabs, panes and agents, with their names, ids and \
                       agent status: everything, or one workspace, or one tab of a workspace",
        annotations(read_only_hint = true)
    )]
    async fn list(&self, Parameters(input): Parameters<ListInput>) -> CallToolResult {
        self.tools.run(input).await
    }

    /// Creates a workspace, tab or pane.
    #[tool(
        description = "Create a workspace, tab or pane with a name the user agreed to. It does \
                       not come to the front; use switch_to for that",
        annotations(destructive_hint = false)
    )]
    async fn create(&self, Parameters(input): Parameters<CreateInput>) -> CallToolResult {
        let policy = Arc::clone(&self.policy);
        self.tools.run(Create { input, policy }).await
    }

    /// Renames a workspace, tab or pane.
    #[tool(
        description = "Rename a workspace, tab or pane to a name the user agreed to. It does not \
                       name agents",
        annotations(destructive_hint = false)
    )]
    async fn rename(&self, Parameters(input): Parameters<RenameInput>) -> CallToolResult {
        self.tools.run(input).await
    }

    /// Brings a workspace, tab, pane or agent to the front.
    #[tool(
        description = "Bring a workspace, tab, pane or agent to the front in Herdr",
        annotations(destructive_hint = false)
    )]
    async fn switch_to(&self, Parameters(input): Parameters<SwitchToInput>) -> CallToolResult {
        self.tools.run(input).await
    }
}
