//! `create`: a new workspace, tab or pane.

use std::{sync::Arc, time::Duration};

use serde::{Deserialize, de::IgnoredAny};
use serde_json::json;

use super::{
    create_request::{CreateInput, CreateRequest, NewPane, NewTab, NewWorkspace, Place},
    folder::{self, Folder, GivenFolder},
    policy::WorkspacePolicy,
    shared::{
        Names, free_among_panes, free_among_tabs, free_among_workspaces, pane_name, refuse_if,
    },
};
use crate::{
    herdr::{HerdrError, Pane, Snapshot, Workspace},
    mcp::{Done, FailedCommand, Tool, ToolError, ToolHerdr, resolve},
    speech::{self, Made, Unnamed},
};

/// Least time `create` gets. It is longer than the four Herdr calls of a new
/// workspace can take together: running out of time after the first command
/// would lose what was made.
pub(crate) const MIN_DEADLINE: Duration = Duration::from_secs(15);

pub(super) struct Create {
    pub(super) input: CreateInput,
    pub(super) policy: Arc<WorkspacePolicy>,
}

impl Tool for Create {
    const NAME: &'static str = "create";
    const ONE_AT_A_TIME: bool = true;

    fn deadline(&self, usual: Duration) -> Duration {
        usual.max(MIN_DEADLINE)
    }

    type Request = CreateRequest;

    fn check(&self) -> Result<CreateRequest, ToolError> {
        self.input.unknown.refuse(Self::NAME)?;
        CreateRequest::parse(&self.input)
    }

    async fn run(self, request: CreateRequest, herdr: ToolHerdr) -> Result<Done, ToolError> {
        let policy = &self.policy;
        match request {
            CreateRequest::Workspace(new) => workspace(&herdr, policy, &new).await,
            CreateRequest::Tab(new) => tab(&herdr, policy, &new).await,
            CreateRequest::Pane(new) => pane(&herdr, policy, &new).await,
        }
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

async fn workspace(
    herdr: &ToolHerdr,
    policy: &WorkspacePolicy,
    new: &NewWorkspace,
) -> Result<Done, ToolError> {
    #[derive(Deserialize)]
    struct Created {
        tab: TabId,
        root_pane: PaneId,
    }

    let snapshot = herdr.snapshot().await?;
    room_for_a_pane(&snapshot, policy)?;
    free_among_workspaces(&snapshot, new, None)?;
    let cwd = new.folder.check(policy).await?;

    let params = json!({ "cwd": cwd, "label": new.name(), "focus": false });
    let Created { tab, root_pane } = herdr.command("workspace.create", params).await?;
    // Alone in the new workspace, so nothing there can have the name already.
    let mut naming = Naming::default();
    naming.tab(herdr, &tab, new).await;
    naming
        .pane(herdr, &root_pane, new, speech::FIRST_PANE)
        .await;
    if naming.0.is_empty() {
        return Ok(speech::created(&Made::Workspace { name: new.name() }).into());
    }
    Ok(naming.partial(&speech::made_workspace(new.name())))
}

async fn tab(herdr: &ToolHerdr, policy: &WorkspacePolicy, new: &NewTab) -> Result<Done, ToolError> {
    #[derive(Deserialize)]
    struct Created {
        root_pane: PaneId,
    }

    let snapshot = herdr.snapshot().await?;
    let workspace = resolve::workspace(&snapshot, &new.workspace)?;
    room_for_a_pane(&snapshot, policy)?;
    free_among_tabs(&snapshot, workspace, new, None)?;
    let pane_name_free = free_among_panes(&snapshot, workspace, &new.first_pane, None);
    let pane_name_free = if new.first_pane.asked_for {
        pane_name_free.map(|()| true)?
    } else {
        // The user never said this name, so its being taken is no reason to
        // refuse the tab.
        pane_name_free.is_ok()
    };
    let cwd = folder(new.folder.as_ref(), &snapshot, workspace, policy).await?;

    let params = json!({
        "workspace_id": workspace.id, "cwd": cwd, "label": new.name(), "focus": false
    });
    let Created { root_pane } = herdr.command("tab.create", params).await?;
    if !pane_name_free {
        return Ok(speech::created_with_unlabeled_pane(new.name(), workspace).into());
    }
    let mut naming = Naming::default();
    naming
        .pane(herdr, &root_pane, &new.first_pane, speech::FIRST_PANE)
        .await;
    let name = new.name();
    if naming.0.is_empty() {
        return Ok(speech::created(&Made::Tab { name, workspace }).into());
    }
    Ok(naming.partial(&speech::made_tab(name, workspace)))
}

async fn pane(
    herdr: &ToolHerdr,
    policy: &WorkspacePolicy,
    new: &NewPane,
) -> Result<Done, ToolError> {
    #[derive(Deserialize)]
    struct Created {
        pane: PaneId,
    }

    let snapshot = herdr.snapshot().await?;
    let workspace = resolve::workspace(&snapshot, &new.workspace)?;
    let target = pane_to_split(&snapshot, workspace, new)?;
    room_for_a_pane(&snapshot, policy)?;
    free_among_panes(&snapshot, workspace, new, None)?;
    let cwd = folder(new.folder.as_ref(), &snapshot, workspace, policy).await?;

    let mut params = json!({
        "target_pane_id": target.id,
        "direction": new.direction,
        "cwd": cwd,
        "focus": false,
    });
    if let Some(ratio) = new.ratio_kept() {
        params["ratio"] = json!(ratio);
    }
    let Created { pane } = herdr.command("pane.split", params).await?;
    let name = new.name();
    let mut naming = Naming::default();
    naming.pane(herdr, &pane, new, &speech::itself(name)).await;
    if naming.0.is_empty() {
        return Ok(speech::created(&Made::Pane { name, workspace }).into());
    }
    // Without its name, the new pane is found by the one next to it.
    let neighbour = pane_name(herdr, &snapshot, workspace, target).await;
    Ok(naming.partial(&speech::pane_next_to(target.label(), &neighbour)))
}

/// The pane to split: the one meant, or the last one of the tab meant.
fn pane_to_split<'a>(
    snapshot: &'a Snapshot,
    workspace: &'a Workspace,
    new: &NewPane,
) -> Result<&'a Pane, ToolError> {
    match new.place {
        Place::Pane => Ok(resolve::pane(snapshot, workspace, &new.next_to)?),
        Place::Tab => {
            let tab = resolve::tab(snapshot, workspace, &new.next_to)?;
            let last = snapshot.panes_of(tab).last();
            last.ok_or_else(|| {
                ToolError::refused("nothing to split", speech::nothing_to_split(tab))
            })
        }
    }
}

/// Every pane uses a terminal, of which the system has a fixed number for all
/// programs. Without a limit, one looping client could take them all.
fn room_for_a_pane(snapshot: &Snapshot, policy: &WorkspacePolicy) -> Result<(), ToolError> {
    let panes = snapshot.panes.len();
    refuse_if(panes >= policy.max_panes, "pane cap", || {
        speech::too_many_panes(panes)
    })
}

async fn folder(
    given: Option<&GivenFolder>,
    snapshot: &Snapshot,
    workspace: &Workspace,
    policy: &WorkspacePolicy,
) -> Result<Folder, ToolError> {
    match given {
        Some(given) => given.check(policy).await,
        None => folder::of_workspace(snapshot, workspace, policy).await,
    }
}

/// The names given to something after it was made.
///
/// A failure here must not fail the tool: the thing exists, and the assistant
/// would try again and make a second one.
#[derive(Default)]
struct Naming(Unnamed);

impl Naming {
    async fn tab(&mut self, herdr: &ToolHerdr, tab: &TabId, new: &impl Names) {
        let params = json!({ "tab_id": tab.tab_id, "label": new.name() });
        self.send(
            herdr,
            "tab.rename",
            params,
            &tab.tab_id,
            new,
            speech::FIRST_TAB,
        )
        .await;
    }

    async fn pane(&mut self, herdr: &ToolHerdr, pane: &PaneId, new: &impl Names, what: &str) {
        let params = json!({ "pane_id": pane.pane_id, "label": new.name() });
        self.send(herdr, "pane.rename", params, &pane.pane_id, new, what)
            .await;
    }

    async fn send(
        &mut self,
        herdr: &ToolHerdr,
        method: &str,
        params: serde_json::Value,
        id: &str,
        new: &impl Names,
        what: &str,
    ) {
        let reply = herdr.command_or_failure::<_, IgnoredAny>(method, params);
        let Err(FailedCommand {
            error,
            may_have_worked,
        }) = reply.await
        else {
            return;
        };
        let label = new.name();
        tracing::warn!(
            method,
            id,
            label,
            what,
            may_have_worked,
            %error,
            "naming something just created failed; it was kept"
        );
        let cause = match error {
            HerdrError::NotRunning => &mut self.0.unreachable,
            _ if may_have_worked => &mut self.0.unconfirmed,
            _ => &mut self.0.failed,
        };
        cause.push(what.to_owned());
    }

    fn partial(&self, made: &str) -> Done {
        Done::Partial(speech::made_but_unnamed(made, &self.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_configured_deadline_counts_only_when_it_is_longer() {
        let create = Create {
            input: serde_json::from_value(json!({})).unwrap(),
            policy: Arc::default(),
        };
        for (configured, used) in [(5, 15), (15, 15), (30, 30)] {
            let deadline = create.deadline(Duration::from_secs(configured));
            assert_eq!(deadline, Duration::from_secs(used));
        }
    }
}
