//! `rename`: a new name for a workspace, tab or pane.

use schemars::JsonSchema;
use serde::{Deserialize, de::IgnoredAny};
use serde_json::json;

use super::{
    input::{Raw, Unknown, no_workspace, which_workspace},
    shared::{Kind, Names, free_among_panes, free_among_tabs, free_among_workspaces, pane_name},
};
use crate::{
    mcp::{Done, Tool, ToolError, ToolHerdr, resolve},
    names, speech,
};

/// What to rename, and to what.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct RenameInput {
    /// What target is.
    #[schemars(with = "Option<Kind>", required)]
    kind: Raw,
    /// What to rename: its name exactly as shown by list, or its id.
    #[schemars(with = "Option<String>", required)]
    target: Raw,
    /// The new name: lowercase letters, digits, hyphens and underscores,
    /// starting with a letter, at most 32 characters.
    #[schemars(with = "Option<String>", required)]
    new_name: Raw,
    /// Only for a tab or pane, which need it: the workspace it is in, by its
    /// name exactly as shown by list, or its id.
    #[schemars(with = "Option<String>")]
    workspace: Raw,
    /// The schema says that there are no others.
    #[serde(flatten)]
    #[schemars(skip)]
    unknown: Unknown,
}

/// A checked request: [`parse`](Self::parse) is the only way to get one.
pub(super) struct RenameRequest {
    target: Target,
    new_name: String,
}

/// References, to be resolved.
enum Target {
    Workspace(String),
    Tab { workspace: String, tab: String },
    Pane { workspace: String, pane: String },
}

impl Names for RenameRequest {
    fn name(&self) -> &str {
        &self.new_name
    }
}

impl RenameRequest {
    fn parse(input: &RenameInput) -> Result<Self, ToolError> {
        if input.kind.is("agent") {
            return Err(ToolError::refused("agent", speech::AGENTS_ARE_NAMED));
        }
        let kind = input
            .kind
            .one_of(speech::KINDS)?
            .ok_or_else(|| ToolError::refused("missing input", speech::needed("kind")))?;
        let target = input.target.needed_text("target")?.to_owned();
        let new_name = input.new_name.needed_text("new name")?;
        // No catch-all arm: a new kind has its own rules for names and scope,
        // and must not fall into those of another.
        let target = match kind {
            Kind::Workspace => {
                no_workspace(&input.workspace)?;
                names::validate_workspace(new_name)?;
                Target::Workspace(target)
            }
            Kind::Tab => {
                let workspace = which_workspace(&input.workspace)?.to_owned();
                names::validate(new_name)?;
                Target::Tab {
                    workspace,
                    tab: target,
                }
            }
            Kind::Pane => {
                let workspace = which_workspace(&input.workspace)?.to_owned();
                names::validate(new_name)?;
                Target::Pane {
                    workspace,
                    pane: target,
                }
            }
        };
        Ok(Self {
            target,
            new_name: new_name.to_owned(),
        })
    }
}

impl Tool for RenameInput {
    const NAME: &'static str = "rename";
    const ONE_AT_A_TIME: bool = true;

    type Request = RenameRequest;

    fn check(&self) -> Result<RenameRequest, ToolError> {
        self.unknown.refuse(Self::NAME)?;
        RenameRequest::parse(self)
    }

    async fn run(self, request: RenameRequest, herdr: ToolHerdr) -> Result<Done, ToolError> {
        let request = &request;
        let new_name = request.name();
        let snapshot = herdr.snapshot().await?;
        // No catch-all arm, for the same reason as above.
        let (method, params, old) = match &request.target {
            Target::Workspace(workspace) => {
                let found = resolve::workspace(&snapshot, workspace)?;
                free_among_workspaces(&snapshot, request, Some(&found.id))?;
                let params = json!({ "workspace_id": found.id, "label": new_name });
                let old = speech::workspace_with_kind(found);
                ("workspace.rename", params, old)
            }
            Target::Tab { workspace, tab } => {
                let workspace = resolve::workspace(&snapshot, workspace)?;
                let found = resolve::tab(&snapshot, workspace, tab)?;
                free_among_tabs(&snapshot, workspace, request, Some(&found.id))?;
                let params = json!({ "tab_id": found.id, "label": new_name });
                ("tab.rename", params, speech::tab_name(Some(found)))
            }
            Target::Pane { workspace, pane } => {
                let workspace = resolve::workspace(&snapshot, workspace)?;
                let found = resolve::pane(&snapshot, workspace, pane)?;
                free_among_panes(&snapshot, workspace, request, Some(&found.id))?;
                let params = json!({ "pane_id": found.id, "label": new_name });
                let old = pane_name(&herdr, &snapshot, workspace, found).await;
                ("pane.rename", params, old.to_string())
            }
        };
        herdr.command::<_, IgnoredAny>(method, params).await?;
        Ok(speech::renamed(&old, new_name).into())
    }
}
