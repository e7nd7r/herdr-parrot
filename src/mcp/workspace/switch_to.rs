//! `switch_to`: brings a workspace, tab, pane or agent to the front.

use schemars::JsonSchema;
use serde::{Deserialize, de::IgnoredAny};
use serde_json::json;

use super::{
    input::{Raw, Unknown, no_workspace, which_workspace},
    shared::pane_name,
};
use crate::{
    mcp::{Done, Tool, ToolError, ToolHerdr, resolve},
    speech::{self, Front},
};

/// What to bring to the front.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct SwitchToInput {
    /// What target is.
    #[schemars(with = "Option<Kind>", required)]
    kind: Raw,
    /// What to bring to the front: its name exactly as shown by list, or its
    /// id. For an agent, its agreed name or the id of its pane.
    #[schemars(with = "Option<String>", required)]
    target: Raw,
    /// Only for a tab, pane or agent, which need it: the workspace it is in, by
    /// its name exactly as shown by list, or its id.
    #[schemars(with = "Option<String>")]
    workspace: Raw,
    /// The schema says that there are no others.
    #[serde(flatten)]
    #[schemars(skip)]
    unknown: Unknown,
}

/// A checked request, with references to be resolved.
pub(super) struct SwitchToRequest {
    kind: Kind,
    target: String,
    /// The workspace itself, or the one the target is in.
    scope: String,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum Kind {
    Workspace,
    Tab,
    Pane,
    Agent,
}

impl Tool for SwitchToInput {
    const NAME: &'static str = "switch_to";

    type Request = SwitchToRequest;

    fn check(&self) -> Result<SwitchToRequest, ToolError> {
        self.unknown.refuse(Self::NAME)?;
        let kind = self
            .kind
            .one_of(speech::KINDS_AND_AGENT)?
            .ok_or_else(|| ToolError::refused("missing input", speech::needed("kind")))?;
        let target = self.target.needed_text("target")?;
        let scope = match kind {
            Kind::Workspace => {
                no_workspace(&self.workspace)?;
                target
            }
            Kind::Tab | Kind::Pane | Kind::Agent => which_workspace(&self.workspace)?,
        };
        Ok(SwitchToRequest {
            kind,
            target: target.to_owned(),
            scope: scope.to_owned(),
        })
    }

    async fn run(self, request: SwitchToRequest, herdr: ToolHerdr) -> Result<Done, ToolError> {
        let SwitchToRequest {
            kind,
            target,
            scope,
        } = &request;
        let snapshot = &herdr.snapshot().await?;
        let workspace = resolve::workspace(snapshot, scope)?;
        let (method, params, front) = match kind {
            Kind::Workspace => (
                "workspace.focus",
                json!({ "workspace_id": workspace.id }),
                Front::Workspace(workspace),
            ),
            Kind::Tab => {
                let tab = resolve::tab(snapshot, workspace, target)?;
                let params = json!({ "tab_id": tab.id });
                ("tab.focus", params, Front::Tab(tab, workspace))
            }
            Kind::Pane => {
                let pane = resolve::pane(snapshot, workspace, target)?;
                let name = pane_name(&herdr, snapshot, workspace, pane).await;
                let params = json!({ "pane_id": pane.id });
                ("pane.focus", params, Front::Pane(name))
            }
            Kind::Agent => {
                let agent = resolve::agent(snapshot, workspace, target)?;
                // The pane id also reaches an agent that has no name.
                let params = json!({ "target": agent.pane_id });
                let front = Front::Agent(agent, snapshot.tab(&agent.tab_id));
                ("agent.focus", params, front)
            }
        };
        herdr.command::<_, IgnoredAny>(method, params).await?;
        Ok(speech::in_front(&front).into())
    }
}
