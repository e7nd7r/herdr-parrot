//! `list`: what is open in Herdr.

use std::fmt::Write;

use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    herdr::{Snapshot, Tab, Workspace},
    mcp::{
        ToolError, ToolHerdr,
        resolve::{self, describe_agent},
    },
    speech,
};

/// What to narrow the list to.
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub(in crate::mcp) struct ListInput {
    /// Only this workspace: its name exactly as shown by list, or its id.
    workspace: Option<String>,
    /// Only this tab of the workspace: its name exactly as shown by list, or
    /// its id. Needs workspace.
    tab: Option<String>,
}

pub(in crate::mcp) async fn list(herdr: ToolHerdr, input: ListInput) -> Result<String, ToolError> {
    if input.tab.is_some() && input.workspace.is_none() {
        return Err(ToolError::Refused(speech::WHICH_WORKSPACE_FOR_TAB.into()));
    }
    let snapshot = herdr.snapshot().await?;
    let Some(workspace) = input.workspace else {
        return Ok(everything(&snapshot));
    };
    let workspace = resolve::workspace(&snapshot, &workspace)?;
    let tabs = match input.tab {
        Some(tab) => vec![resolve::tab(&snapshot, workspace, &tab)?],
        None => snapshot.tabs_of(workspace).collect(),
    };
    Ok(tree(&snapshot, workspace, &tabs))
}

fn everything(snapshot: &Snapshot) -> String {
    if snapshot.workspaces.is_empty() {
        return "Herdr has no workspaces.".to_owned();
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
    let mut text = entity("workspace", workspace.label(), &workspace.id);
    // Writing to a string cannot fail.
    for tab in tabs {
        let _ = write!(text, "\n  {}", entity("tab", tab.label(), &tab.id));
        for pane in snapshot.panes_of(tab) {
            let agent = snapshot
                .agent_in(pane)
                .map_or_else(|| "no agent".to_owned(), describe_agent);
            let pane = entity("pane", pane.label(), &pane.id);
            let _ = write!(text, "\n    {pane}: {agent}");
        }
    }
    text
}

fn entity(kind: &str, label: Option<&str>, id: &str) -> String {
    match label {
        Some(label) => format!("{kind} {label} (id {id})"),
        None => format!("unlabeled {kind} (id {id})"),
    }
}
