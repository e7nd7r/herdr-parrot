//! `list`: what is open in Herdr.

use std::fmt::Write;

use schemars::JsonSchema;
use serde::Deserialize;

use super::input::{Raw, Unknown};
use crate::{
    herdr::{Snapshot, Tab, Workspace},
    mcp::{Done, Tool, ToolError, ToolHerdr, resolve},
    speech::{self, Thing, listed, listed_agent},
};

/// What to narrow the list to.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct ListInput {
    /// Only this workspace: its name exactly as shown by list, or its id.
    #[schemars(with = "Option<String>")]
    workspace: Raw,
    /// Only this tab of the workspace: its name exactly as shown by list, or
    /// its id. Needs workspace.
    #[schemars(with = "Option<String>")]
    tab: Raw,
    /// The schema says that there are no others.
    #[serde(flatten)]
    #[schemars(skip)]
    unknown: Unknown,
}

/// References, to be resolved.
pub(super) enum ListRequest {
    Everything,
    Workspace(String),
    Tab { workspace: String, tab: String },
}

impl Tool for ListInput {
    const NAME: &'static str = "list";

    type Request = ListRequest;

    fn check(&self) -> Result<ListRequest, ToolError> {
        self.unknown.refuse(Self::NAME)?;
        let workspace = self.workspace.reference("workspace")?.map(str::to_owned);
        let tab = self.tab.reference("tab")?.map(str::to_owned);
        match (workspace, tab) {
            (None, None) => Ok(ListRequest::Everything),
            (Some(workspace), None) => Ok(ListRequest::Workspace(workspace)),
            (Some(workspace), Some(tab)) => Ok(ListRequest::Tab { workspace, tab }),
            (None, Some(_)) => Err(ToolError::refused(
                "missing input",
                speech::WHICH_WORKSPACE_FOR_TAB,
            )),
        }
    }

    async fn run(self, request: ListRequest, herdr: ToolHerdr) -> Result<Done, ToolError> {
        let snapshot = herdr.snapshot().await?;
        let text = match request {
            ListRequest::Everything => everything(&snapshot),
            ListRequest::Workspace(workspace) => {
                let workspace = resolve::workspace(&snapshot, &workspace)?;
                let tabs: Vec<_> = snapshot.tabs_of(workspace).collect();
                tree(&snapshot, workspace, &tabs)
            }
            ListRequest::Tab { workspace, tab } => {
                let workspace = resolve::workspace(&snapshot, &workspace)?;
                let tab = resolve::tab(&snapshot, workspace, &tab)?;
                tree(&snapshot, workspace, &[tab])
            }
        };
        Ok(text.into())
    }
}

fn everything(snapshot: &Snapshot) -> String {
    if snapshot.workspaces.is_empty() {
        return speech::NO_WORKSPACES.to_owned();
    }
    let trees: Vec<_> = snapshot
        .workspaces
        .iter()
        .map(|w| tree(snapshot, w, &snapshot.tabs_of(w).collect::<Vec<_>>()))
        .collect();
    trees.join("\n")
}

/// `workspace` with `tabs` and their panes, one line each, indented by
/// containment.
fn tree(snapshot: &Snapshot, workspace: &Workspace, tabs: &[&Tab]) -> String {
    let mut text = listed(Thing::Workspace, workspace.label(), &workspace.id);
    // Writing to a string cannot fail.
    for tab in tabs {
        let _ = write!(text, "\n  {}", listed(Thing::Tab, tab.label(), &tab.id));
        for pane in snapshot.panes_of(tab) {
            let agent = listed_agent(snapshot.agent_in(pane));
            let pane = listed(Thing::Pane, pane.label(), &pane.id);
            let _ = write!(text, "\n    {pane}: {agent}");
        }
    }
    text
}
