//! What the tools that change something have in common: the kinds they accept,
//! the checks they make before sending anything, and how a pane is called.

use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    herdr::{Agent, Pane, Snapshot, Workspace},
    mcp::{ToolError, ToolHerdr},
    speech::{self, PaneName, Thing},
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

/// Something that was checked and gives a name to a workspace, tab or pane.
///
/// Whatever sends a label takes one of these instead of text, so a label that
/// was never checked cannot reach Herdr.
pub(super) trait Names {
    /// The checked name.
    fn name(&self) -> &str;
}

/// Refuses a name that another workspace has. `renamed` is the id of the
/// workspace being renamed, which cannot clash with itself.
pub(super) fn free_among_workspaces(
    snapshot: &Snapshot,
    new: &impl Names,
    renamed: Option<&str>,
) -> Result<(), ToolError> {
    let mut others = snapshot
        .workspaces
        .iter()
        .filter(|w| Some(w.id.as_str()) != renamed);
    let taken = others.any(|w| w.label() == Some(new.name()));
    refuse_if(taken, "name taken", || {
        speech::name_taken(Thing::Workspace, new.name(), None)
    })
}

/// As [`free_among_workspaces`], for a tab among the tabs of `workspace`.
pub(super) fn free_among_tabs(
    snapshot: &Snapshot,
    workspace: &Workspace,
    new: &impl Names,
    renamed: Option<&str>,
) -> Result<(), ToolError> {
    let taken = snapshot
        .tabs_of(workspace)
        .filter(|t| Some(t.id.as_str()) != renamed)
        .any(|t| t.label() == Some(new.name()));
    refuse_if(taken, "name taken", || {
        speech::name_taken(Thing::Tab, new.name(), Some(workspace))
    })
}

/// As [`free_among_workspaces`], for a pane among all the panes of `workspace`,
/// whatever their tab.
pub(super) fn free_among_panes(
    snapshot: &Snapshot,
    workspace: &Workspace,
    new: &impl Names,
    renamed: Option<&str>,
) -> Result<(), ToolError> {
    let taken = snapshot
        .panes_in(workspace)
        .filter(|p| Some(p.id.as_str()) != renamed)
        .any(|p| p.label() == Some(new.name()));
    refuse_if(taken, "name taken", || {
        speech::name_taken(Thing::Pane, new.name(), Some(workspace))
    })
}

pub(super) fn refuse_if(
    refuse: bool,
    reason: &'static str,
    sentence: impl FnOnce() -> String,
) -> Result<(), ToolError> {
    if refuse {
        return Err(ToolError::refused(reason, sentence()));
    }
    Ok(())
}

/// What to call `pane`. One with neither a label nor a named agent is described
/// by what runs in it, which takes one more request to Herdr.
pub(super) async fn pane_name(
    herdr: &ToolHerdr,
    snapshot: &Snapshot,
    workspace: &Workspace,
    pane: &Pane,
) -> PaneName {
    let tab = snapshot.tab(&pane.tab_id);
    if let Some(label) = pane.label() {
        return PaneName::labeled(label, tab);
    }
    if let Some(agent) = snapshot.agent_in(pane).and_then(Agent::name) {
        return PaneName::of_agent(agent, tab);
    }
    // Only the wording depends on it, so a failure is no reason to stop.
    let processes = herdr.process_info(&pane.id).await;
    if let Err(error) = &processes {
        tracing::debug!(%error, "what runs in the pane is unknown");
    }
    if let Some(command) = processes.as_ref().ok().and_then(|p| p.command()) {
        return PaneName::running(command, tab, workspace);
    }
    match pane.cwd.as_deref().filter(|cwd| !cwd.is_empty()) {
        Some(cwd) => PaneName::in_folder(cwd, std::env::home_dir().as_deref(), tab),
        None => PaneName::unknown(tab),
    }
}
