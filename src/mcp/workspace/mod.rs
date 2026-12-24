//! The tools that organize Herdr's workspaces, tabs, panes and agents.

mod create;
mod folder;
mod list;
mod policy;
mod rename;
mod shared;
mod switch_to;

use rmcp::{handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router};

use super::Parrot;
use create::CreateInput;
use list::ListInput;
pub use policy::WorkspacePolicy;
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
        self.tools
            .run("list", |herdr| list::list(herdr, input))
            .await
    }

    /// Creates a workspace, tab or pane.
    #[tool(
        description = "Create a workspace, tab or pane with a name the user agreed to. It does \
                       not come to the front; use switch_to for that"
    )]
    async fn create(&self, Parameters(input): Parameters<CreateInput>) -> CallToolResult {
        self.tools
            .run_with_deadline("create", create::DEADLINE, |herdr| {
                create::create(herdr, input)
            })
            .await
    }

    /// Renames a workspace, tab or pane.
    #[tool(
        description = "Rename a workspace, tab or pane to a name the user agreed to. It does not \
                       name agents"
    )]
    async fn rename(&self, Parameters(input): Parameters<RenameInput>) -> CallToolResult {
        self.tools
            .run("rename", |herdr| rename::rename(herdr, input))
            .await
    }

    /// Brings a workspace, tab, pane or agent to the front.
    #[tool(description = "Bring a workspace, tab, pane or agent to the front in Herdr")]
    async fn switch_to(&self, Parameters(input): Parameters<SwitchToInput>) -> CallToolResult {
        self.tools
            .run("switch_to", |herdr| switch_to::switch_to(herdr, input))
            .await
    }
}
