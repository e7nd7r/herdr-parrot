//! `switch_to`: brings a workspace, tab, pane or agent to the front.

use schemars::JsonSchema;
use serde::{Deserialize, de::IgnoredAny};
use serde_json::json;

use super::shared::{needed, pane_name, tab_name, which_workspace, workspace_name};
use crate::{
    herdr::{Agent, Snapshot, Tab},
    mcp::{ToolError, ToolHerdr, resolve},
};

/// What to bring to the front.
#[derive(Debug, Deserialize, JsonSchema)]
pub(super) struct SwitchToInput {
    /// What target is.
    #[schemars(required)]
    kind: Option<Target>,
    /// What to bring to the front: its name exactly as shown by list, or its
    /// id. For an agent, its agreed name or the id of its pane.
    #[schemars(required)]
    target: Option<String>,
    /// The workspace it is in: its name exactly as shown by list, or its id.
    /// Needed for a tab, pane or agent.
    workspace: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum Target {
    Workspace,
    Tab,
    Pane,
    Agent,
}

pub(super) async fn switch_to(herdr: ToolHerdr, input: SwitchToInput) -> Result<String, ToolError> {
    let kind = needed(input.kind, "kind")?;
    let target = needed(input.target.as_deref(), "target")?;
    let scope = match kind {
        Target::Workspace => target,
        Target::Tab | Target::Pane | Target::Agent => which_workspace(input.workspace.as_deref())?,
    };

    let snapshot = herdr.snapshot().await?;
    let workspace = resolve::workspace(&snapshot, scope)?;
    let (method, params, front) = match kind {
        Target::Workspace => (
            "workspace.focus",
            json!({ "workspace_id": workspace.id }),
            workspace_name(workspace).to_owned(),
        ),
        Target::Tab => {
            let tab = resolve::tab(&snapshot, workspace, target)?;
            let front = format!("{} in {}", tab_name(tab), workspace_name(workspace));
            ("tab.focus", json!({ "tab_id": tab.id }), front)
        }
        Target::Pane => {
            let pane = resolve::pane(&snapshot, workspace, target)?;
            let name = pane_name(&snapshot, pane);
            let front = format!("{name} in {}", parent(&snapshot, &pane.tab_id));
            ("pane.focus", json!({ "pane_id": pane.id }), front)
        }
        Target::Agent => {
            let agent = resolve::agent(&snapshot, workspace, target)?;
            let front = format!(
                "{} in {}",
                agent_name(agent),
                parent(&snapshot, &agent.tab_id)
            );
            // The pane id also reaches an agent that has no name.
            ("agent.focus", json!({ "target": agent.pane_id }), front)
        }
    };
    herdr.command::<_, IgnoredAny>(method, params).await?;
    Ok(format!("{} is in front.", capitalized(&front)))
}

fn parent(snapshot: &Snapshot, tab_id: &str) -> String {
    let tab: Option<&Tab> = snapshot.tabs.iter().find(|tab| tab.id == tab_id);
    tab.map_or_else(|| "an unlabeled tab".to_owned(), tab_name)
}

fn agent_name(agent: &Agent) -> String {
    match agent.name() {
        Some(name) => format!("the {name} agent"),
        None => format!("a {}", resolve::unnamed(agent)),
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}
