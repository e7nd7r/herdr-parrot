//! The tools that organize Herdr's workspaces, tabs, panes and agents.

mod list;

use rmcp::{handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router};

use super::Parrot;
use list::ListInput;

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
}
