//! `create`: a new workspace, tab or pane.

use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::IgnoredAny};
use serde_json::json;

use super::{
    folder,
    shared::{
        Kind, free_pane_label, free_tab_label, free_workspace_label, needed, pane_name,
        which_workspace, workspace_name,
    },
};
use crate::{
    herdr::{HerdrError, Pane, Snapshot, Workspace},
    mcp::{ToolError, ToolHerdr, resolve},
    names, speech,
};

/// Longer than the four Herdr calls of a new workspace can take together:
/// running out of time after the first command would lose what was made.
pub(super) const DEADLINE: Duration = Duration::from_secs(15);

/// What to create, and where.
#[derive(Debug, Deserialize, JsonSchema)]
pub(super) struct CreateInput {
    /// What to create.
    #[schemars(required)]
    kind: Option<Kind>,
    /// Its name: lowercase letters, digits, hyphens and underscores, starting
    /// with a letter, at most 32 characters.
    #[schemars(required)]
    name: Option<String>,
    /// The workspace to create it in: its name exactly as shown by list, or its
    /// id. Needed for a tab or pane.
    workspace: Option<String>,
    /// The folder it starts in: absolute, or starting with ~. Needed for a
    /// workspace; a tab or pane starts in its workspace's folder by default.
    path: Option<String>,
    /// For a tab: the name of its first pane. The tab's own name by default.
    pane_name: Option<String>,
    /// For a pane: whether "in" is a tab or a pane.
    in_kind: Option<Place>,
    /// For a pane: the pane to split, or the tab whose last pane to split. Its
    /// name exactly as shown by list, or its id.
    r#in: Option<String>,
    /// For a pane: which side of the split pane it goes on. Right by default.
    direction: Option<Direction>,
    /// For a pane: its share of the split, from 0.1 to 0.9; 0.3 makes a small
    /// pane.
    ratio: Option<f64>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum Place {
    Tab,
    Pane,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum Direction {
    #[default]
    Right,
    Down,
}

pub(super) async fn create(herdr: ToolHerdr, input: CreateInput) -> Result<String, ToolError> {
    let kind = needed(input.kind, "kind")?;
    let name = needed(input.name.as_deref(), "name")?;
    match kind {
        Kind::Workspace => workspace(&herdr, name, input.path.as_deref()).await,
        Kind::Tab => tab(&herdr, name, &input).await,
        Kind::Pane => pane(&herdr, name, &input).await,
    }
}

#[derive(Deserialize)]
struct TabId {
    tab_id: String,
}

#[derive(Deserialize)]
struct PaneId {
    pane_id: String,
}

async fn workspace(herdr: &ToolHerdr, name: &str, path: Option<&str>) -> Result<String, ToolError> {
    #[derive(Deserialize)]
    struct Created {
        tab: TabId,
        root_pane: PaneId,
    }

    names::validate_workspace(name)?;
    let path = path.ok_or_else(|| ToolError::Refused(speech::WHICH_FOLDER.into()))?;
    let cwd = folder::given(path).await?;
    free_workspace_label(&herdr.snapshot().await?, name, None)?;

    let params = json!({ "cwd": cwd, "label": name, "focus": false });
    let Created { tab, root_pane } = herdr.command("workspace.create", params).await?;
    // Alone in the new workspace, so nothing there can have the name already.
    let mut naming = Naming::default();
    naming.tab(herdr, &tab.tab_id, name).await;
    naming
        .pane(herdr, &root_pane.pane_id, name, "its first pane")
        .await;
    Ok(naming.outcome(
        &format!("Created workspace {name}."),
        &format!("workspace {name}"),
    ))
}

async fn tab(herdr: &ToolHerdr, name: &str, input: &CreateInput) -> Result<String, ToolError> {
    #[derive(Deserialize)]
    struct Created {
        root_pane: PaneId,
    }

    let workspace = which_workspace(input.workspace.as_deref())?;
    names::validate(name)?;
    if let Some(pane_name) = &input.pane_name {
        names::validate(pane_name)?;
    }
    let given = given_folder(input).await?;

    let snapshot = herdr.snapshot().await?;
    let workspace = resolve::workspace(&snapshot, workspace)?;
    free_tab_label(&snapshot, workspace, name, None)?;
    let pane_label_free = free_pane_label(
        &snapshot,
        workspace,
        input.pane_name.as_deref().unwrap_or(name),
        None,
    );
    let pane_name = match &input.pane_name {
        Some(pane_name) => {
            pane_label_free?;
            Some(pane_name.as_str())
        }
        // The user never said this name, so its being taken is no reason to
        // refuse the tab.
        None => pane_label_free.is_ok().then_some(name),
    };
    let cwd = folder_or_default(given, &snapshot, workspace)?;

    let params = json!({
        "workspace_id": workspace.id, "cwd": cwd, "label": name, "focus": false
    });
    let Created { root_pane } = herdr.command("tab.create", params).await?;
    let made = format!("tab {name} in {}", workspace_name(workspace));
    let Some(pane_name) = pane_name else {
        return Ok(format!(
            "Created {made}. Its first pane is unlabeled, because {name} is taken in {}.",
            workspace_name(workspace)
        ));
    };
    let mut naming = Naming::default();
    naming
        .pane(herdr, &root_pane.pane_id, pane_name, "its first pane")
        .await;
    Ok(naming.outcome(&format!("Created {made}."), &made))
}

async fn pane(herdr: &ToolHerdr, name: &str, input: &CreateInput) -> Result<String, ToolError> {
    #[derive(Deserialize)]
    struct Created {
        pane: PaneId,
    }

    let workspace = which_workspace(input.workspace.as_deref())?;
    let (Some(place), Some(reference)) = (input.in_kind, input.r#in.as_deref()) else {
        return Err(ToolError::Refused(speech::NEXT_TO_WHAT.into()));
    };
    names::validate(name)?;
    if input.ratio.is_some_and(|r| !(0.1..=0.9).contains(&r)) {
        return Err(ToolError::Refused(speech::BAD_RATIO.into()));
    }
    let given = given_folder(input).await?;

    let snapshot = herdr.snapshot().await?;
    let workspace = resolve::workspace(&snapshot, workspace)?;
    let target = pane_to_split(&snapshot, workspace, place, reference)?;
    free_pane_label(&snapshot, workspace, name, None)?;
    let cwd = folder_or_default(given, &snapshot, workspace)?;

    let mut params = json!({
        "target_pane_id": target.id,
        "direction": input.direction.unwrap_or_default(),
        "cwd": cwd,
        "focus": false,
    });
    if let Some(ratio) = input.ratio {
        // Herdr's ratio is the share kept by the pane that is split.
        params["ratio"] = json!(1.0 - ratio);
    }
    let Created { pane } = herdr.command("pane.split", params).await?;
    let mut naming = Naming::default();
    naming
        .pane(herdr, &pane.pane_id, name, &format!("it {name}"))
        .await;
    let neighbour = target
        .label()
        .map_or_else(|| pane_name(&snapshot, target), str::to_owned);
    Ok(naming.outcome(
        &format!("Created pane {name} in {}.", workspace_name(workspace)),
        &format!("the pane next to {neighbour}"),
    ))
}

/// The pane `reference` means; for a tab, its last one.
fn pane_to_split<'a>(
    snapshot: &'a Snapshot,
    workspace: &'a Workspace,
    place: Place,
    reference: &str,
) -> Result<&'a Pane, ToolError> {
    match place {
        Place::Pane => Ok(resolve::pane(snapshot, workspace, reference)?),
        Place::Tab => {
            let tab = resolve::tab(snapshot, workspace, reference)?;
            let last = snapshot.panes_of(tab).last();
            Ok(last.ok_or_else(|| HerdrError::Malformed("a tab without panes".into()))?)
        }
    }
}

async fn given_folder(input: &CreateInput) -> Result<Option<String>, ToolError> {
    match &input.path {
        Some(path) => Ok(Some(folder::given(path).await?)),
        None => Ok(None),
    }
}

fn folder_or_default(
    given: Option<String>,
    snapshot: &Snapshot,
    workspace: &Workspace,
) -> Result<String, ToolError> {
    given.map_or_else(|| folder::of_workspace(snapshot, workspace), Ok)
}

/// The names given to something after it was made.
///
/// A failure here must not fail the tool: the thing exists, and the assistant
/// would try again and make a second one.
#[derive(Default)]
struct Naming {
    refused: Vec<String>,
    unconfirmed: Vec<String>,
}

impl Naming {
    async fn tab(&mut self, herdr: &ToolHerdr, id: &str, label: &str) {
        let params = json!({ "tab_id": id, "label": label });
        let result = herdr.command("tab.rename", params).await;
        self.record(result, "its first tab");
    }

    async fn pane(&mut self, herdr: &ToolHerdr, id: &str, label: &str, what: &str) {
        let params = json!({ "pane_id": id, "label": label });
        let result = herdr.command("pane.rename", params).await;
        self.record(result, what);
    }

    fn record(&mut self, result: Result<IgnoredAny, HerdrError>, what: &str) {
        if let Err(error) = result {
            tracing::warn!(%error, "naming something just created failed");
            if error.is_definite() {
                self.refused.push(what.to_owned());
            } else {
                self.unconfirmed.push(what.to_owned());
            }
        }
    }

    /// `created` when every name was given, else what is there and what is not.
    fn outcome(self, created: &str, made: &str) -> String {
        let refused = self.refused.join(" or ");
        let unconfirmed = self.unconfirmed.join(" and ");
        match (refused.as_str(), unconfirmed.as_str()) {
            ("", "") => created.to_owned(),
            (_, "") => format!("I made {made}, but couldn't name {refused}."),
            ("", _) => format!(
                "I made {made}; naming {unconfirmed} was sent, but I don't have a confirmation yet."
            ),
            _ => format!(
                "I made {made}, but couldn't name {refused}; naming {unconfirmed} was sent, but I \
                 don't have a confirmation yet."
            ),
        }
    }
}
