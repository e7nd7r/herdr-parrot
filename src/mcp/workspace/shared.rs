//! What the tools that change something have in common: the kinds they accept,
//! the checks they make before sending anything, and how they name things.

use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    herdr::{Agent, Pane, Snapshot, Tab, Workspace},
    mcp::ToolError,
    speech,
};

/// The kinds that can be created and renamed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
pub(super) enum Kind {
    Workspace,
    Tab,
    Pane,
}

/// An input the tool cannot do without. The schema requires it or says when it
/// is needed; a call that leaves it out anyway is answered in words, because a
/// protocol error looks like a broken server.
pub(super) fn needed<T>(input: Option<T>, name: &str) -> Result<T, ToolError> {
    input.ok_or_else(|| ToolError::Refused(format!("I need the {name} for that.")))
}

/// As [`needed`], for the workspace to act in. There is no fallback to the
/// focused one: the user may not be able to see which one that is.
pub(super) fn which_workspace(input: Option<&str>) -> Result<&str, ToolError> {
    input.ok_or_else(|| ToolError::Refused(speech::WHICH_WORKSPACE.into()))
}

/// Refuses a workspace label that another workspace has. `renamed` is the id of
/// the workspace being renamed, which cannot clash with itself.
pub(super) fn free_workspace_label(
    snapshot: &Snapshot,
    label: &str,
    renamed: Option<&str>,
) -> Result<(), ToolError> {
    let taken = snapshot
        .workspaces
        .iter()
        .any(|w| w.label() == Some(label) && Some(w.id.as_str()) != renamed);
    refuse_if(taken, || {
        format!("There's already a workspace called {label}.")
    })
}

/// As [`free_workspace_label`], for a tab among the tabs of `workspace`.
pub(super) fn free_tab_label(
    snapshot: &Snapshot,
    workspace: &Workspace,
    label: &str,
    renamed: Option<&str>,
) -> Result<(), ToolError> {
    let taken = snapshot
        .tabs_of(workspace)
        .any(|t| t.label() == Some(label) && Some(t.id.as_str()) != renamed);
    refuse_if(taken, || {
        let workspace = workspace_name(workspace);
        format!("There's already a tab called {label} in {workspace}.")
    })
}

/// As [`free_workspace_label`], for a pane among all the panes of `workspace`,
/// whatever their tab.
pub(super) fn free_pane_label(
    snapshot: &Snapshot,
    workspace: &Workspace,
    label: &str,
    renamed: Option<&str>,
) -> Result<(), ToolError> {
    let taken = snapshot
        .panes_in(workspace)
        .any(|p| p.label() == Some(label) && Some(p.id.as_str()) != renamed);
    refuse_if(taken, || {
        let workspace = workspace_name(workspace);
        format!("There's already a pane called {label} in {workspace}.")
    })
}

fn refuse_if(refuse: bool, sentence: impl FnOnce() -> String) -> Result<(), ToolError> {
    if refuse {
        return Err(ToolError::Refused(sentence()));
    }
    Ok(())
}

/// `pergamini`. Like the names below it never contains an id, because it is
/// meant to be read aloud.
pub(super) fn workspace_name(workspace: &Workspace) -> &str {
    workspace.label().unwrap_or("an unlabeled workspace")
}

/// `tab tests`.
pub(super) fn tab_name(tab: &Tab) -> String {
    tab.label()
        .map_or_else(|| "an unlabeled tab".to_owned(), |l| format!("tab {l}"))
}

/// `pane api`, or `the backend agent's pane` when only its agent has a name.
pub(super) fn pane_name(snapshot: &Snapshot, pane: &Pane) -> String {
    match (pane.label(), snapshot.agent_in(pane).and_then(Agent::name)) {
        (Some(label), _) => format!("pane {label}"),
        (None, Some(agent)) => format!("the {agent} agent's pane"),
        (None, None) => "an unlabeled pane".to_owned(),
    }
}
