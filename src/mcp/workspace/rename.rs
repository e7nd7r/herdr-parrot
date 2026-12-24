//! `rename`: a new name for a workspace, tab or pane.

use schemars::JsonSchema;
use serde::{Deserialize, de::IgnoredAny};
use serde_json::json;

use super::shared::{
    Kind, free_pane_label, free_tab_label, free_workspace_label, needed, pane_name, tab_name,
    which_workspace,
};
use crate::{
    mcp::{ToolError, ToolHerdr, resolve},
    names,
};

/// What to rename, and to what.
#[derive(Debug, Deserialize, JsonSchema)]
pub(super) struct RenameInput {
    /// What target is.
    #[schemars(required)]
    kind: Option<Kind>,
    /// What to rename: its name exactly as shown by list, or its id.
    #[schemars(required)]
    target: Option<String>,
    /// The new name: lowercase letters, digits, hyphens and underscores,
    /// starting with a letter, at most 32 characters.
    #[schemars(required)]
    new_name: Option<String>,
    /// The workspace it is in: its name exactly as shown by list, or its id.
    /// Needed for a tab or pane.
    workspace: Option<String>,
}

pub(super) async fn rename(herdr: ToolHerdr, input: RenameInput) -> Result<String, ToolError> {
    let kind = needed(input.kind, "kind")?;
    let target = needed(input.target.as_deref(), "target")?;
    let new_name = needed(input.new_name.as_deref(), "new name")?;

    let (method, params, old) = if kind == Kind::Workspace {
        names::validate_workspace(new_name)?;
        let snapshot = herdr.snapshot().await?;
        let found = resolve::workspace(&snapshot, target)?;
        free_workspace_label(&snapshot, new_name, Some(&found.id))?;
        let old = found.label().map_or_else(
            || "an unlabeled workspace".to_owned(),
            |label| format!("workspace {label}"),
        );
        let params = json!({ "workspace_id": found.id, "label": new_name });
        ("workspace.rename", params, old)
    } else {
        let workspace = which_workspace(input.workspace.as_deref())?;
        names::validate(new_name)?;
        let snapshot = herdr.snapshot().await?;
        let workspace = resolve::workspace(&snapshot, workspace)?;
        if kind == Kind::Tab {
            let found = resolve::tab(&snapshot, workspace, target)?;
            free_tab_label(&snapshot, workspace, new_name, Some(&found.id))?;
            let params = json!({ "tab_id": found.id, "label": new_name });
            ("tab.rename", params, tab_name(found))
        } else {
            let found = resolve::pane(&snapshot, workspace, target)?;
            free_pane_label(&snapshot, workspace, new_name, Some(&found.id))?;
            let params = json!({ "pane_id": found.id, "label": new_name });
            ("pane.rename", params, pane_name(&snapshot, found))
        }
    };
    herdr.command::<_, IgnoredAny>(method, params).await?;
    Ok(format!("Renamed {old} to {new_name}."))
}
