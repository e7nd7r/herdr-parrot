//! `list`: what is open in Herdr.

use std::fmt::Write;

use schemars::JsonSchema;
use serde::Deserialize;

use super::input::Raw;
use crate::{
    herdr::{Snapshot, Tab, Workspace},
    mcp::{Done, Tool, ToolError, ToolHerdr, resolve},
    speech::{self, Thing, listed, listed_agent},
};

/// What to narrow the list to.
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub(super) struct ListInput {
    /// Only this workspace: its name exactly as shown by list, or its id.
    #[schemars(with = "Option<String>")]
    workspace: Raw,
    /// Only this tab of the workspace: its name exactly as shown by list, or
    /// its id. Needs workspace.
    #[schemars(with = "Option<String>")]
    tab: Raw,
}

impl Tool for ListInput {
    const NAME: &'static str = "list";

    async fn run(self, herdr: ToolHerdr) -> Result<Done, ToolError> {
        let workspace = self.workspace.text("workspace")?;
        let tab = self.tab.text("tab")?;
        if tab.is_some() && workspace.is_none() {
            return Err(ToolError::refused(
                "missing input",
                speech::WHICH_WORKSPACE_FOR_TAB,
            ));
        }
        let snapshot = herdr.snapshot().await?;
        let Some(workspace) = workspace else {
            return Ok(everything(&snapshot).into());
        };
        let workspace = resolve::workspace(&snapshot, workspace)?;
        let tabs = match tab {
            Some(tab) => vec![resolve::tab(&snapshot, workspace, tab)?],
            None => snapshot.tabs_of(workspace).collect(),
        };
        Ok(tree(&snapshot, workspace, &tabs).into())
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
