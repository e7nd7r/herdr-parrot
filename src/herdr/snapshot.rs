//! Everything open in Herdr at one moment, as `session.snapshot` reports it.
//!
//! Only the fields Parrot uses are decoded, so fields that a newer Herdr adds
//! or changes elsewhere cannot break it.

use std::fmt;

use serde::Deserialize;

/// Herdr's workspaces, tabs, panes and agents, each list in Herdr's order.
#[derive(Debug, Clone, Deserialize)]
pub struct Snapshot {
    /// Every workspace.
    pub workspaces: Vec<Workspace>,
    /// Every tab of every workspace.
    pub tabs: Vec<Tab>,
    /// Every pane of every tab.
    pub panes: Vec<Pane>,
    /// Every running agent.
    pub agents: Vec<Agent>,
}

/// A workspace.
#[derive(Debug, Clone, Deserialize)]
pub struct Workspace {
    /// Herdr's id, such as `wA`.
    #[serde(rename = "workspace_id")]
    pub id: String,
    label: Option<String>,
    /// The checkout it belongs to, when Herdr groups it with worktrees.
    pub worktree: Option<Worktree>,
}

/// How a workspace relates to a Git repository.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Worktree {
    /// Shared by every workspace of the same repository.
    pub repo_key: String,
    /// False for the main checkout.
    pub is_linked_worktree: bool,
}

/// A tab.
#[derive(Debug, Clone, Deserialize)]
pub struct Tab {
    /// Herdr's id, such as `wA:t1`.
    #[serde(rename = "tab_id")]
    pub id: String,
    /// The id of its workspace.
    pub workspace_id: String,
    label: Option<String>,
}

/// A pane.
#[derive(Debug, Clone, Deserialize)]
pub struct Pane {
    /// Herdr's id, such as `wA:p1`.
    #[serde(rename = "pane_id")]
    pub id: String,
    /// The id of its workspace.
    pub workspace_id: String,
    /// The id of its tab.
    pub tab_id: String,
    /// The folder it works in, when Herdr knows it.
    pub cwd: Option<String>,
    label: Option<String>,
}

/// An agent running in a pane.
#[derive(Debug, Clone, Deserialize)]
pub struct Agent {
    /// The id of the pane it runs in.
    pub pane_id: String,
    /// The id of its workspace.
    pub workspace_id: String,
    /// The id of its tab.
    pub tab_id: String,
    /// Which agent it is, such as `claude`.
    #[serde(rename = "agent")]
    pub kind: Option<String>,
    name: Option<String>,
    /// What it is doing.
    #[serde(rename = "agent_status")]
    pub status: AgentStatus,
}

/// What an agent is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    /// Waiting for a prompt.
    Idle,
    /// Working on one.
    Working,
    /// Waiting for the user to answer something.
    Blocked,
    /// Finished, and not looked at yet.
    Done,
    /// Herdr cannot tell, or reported a status this version does not know.
    #[serde(other)]
    Unknown,
}

impl fmt::Display for AgentStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Unknown => "unknown",
        })
    }
}

impl Workspace {
    /// Its label, unless it counts as unlabeled: missing, empty, or shaped like
    /// a workspace id, which must always mean the workspace with that id.
    #[must_use]
    pub fn label(&self) -> Option<&str> {
        self.label
            .as_deref()
            .filter(|label| !label.is_empty() && !is_workspace_id(label))
    }
}

impl Tab {
    /// Its label, unless it counts as unlabeled: missing, empty, shaped like a
    /// tab or pane id, or only digits. Herdr labels a tab nobody named with its
    /// current position, which shifts when an earlier tab closes.
    #[must_use]
    pub fn label(&self) -> Option<&str> {
        self.label
            .as_deref()
            .filter(|label| !label.bytes().all(|b| b.is_ascii_digit()) && !is_tab_or_pane_id(label))
    }
}

impl Pane {
    /// Its label, unless it counts as unlabeled: missing, empty, or shaped like
    /// a tab or pane id.
    #[must_use]
    pub fn label(&self) -> Option<&str> {
        self.label
            .as_deref()
            .filter(|label| !label.is_empty() && !is_tab_or_pane_id(label))
    }
}

impl Agent {
    /// The name agreed with the user, if there is one.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref().filter(|name| !name.is_empty())
    }
}

impl Snapshot {
    /// The tabs of `workspace`.
    pub fn tabs_of<'a>(&'a self, workspace: &'a Workspace) -> impl Iterator<Item = &'a Tab> {
        self.tabs
            .iter()
            .filter(|tab| tab.workspace_id == workspace.id)
    }

    /// The panes of `tab`.
    pub fn panes_of<'a>(&'a self, tab: &'a Tab) -> impl Iterator<Item = &'a Pane> {
        self.panes.iter().filter(|pane| pane.tab_id == tab.id)
    }

    /// The panes of every tab of `workspace`.
    pub fn panes_in<'a>(&'a self, workspace: &'a Workspace) -> impl Iterator<Item = &'a Pane> {
        self.panes
            .iter()
            .filter(|pane| pane.workspace_id == workspace.id)
    }

    /// The tab with this id.
    #[must_use]
    pub fn tab(&self, id: &str) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    /// The agent running in `pane`, if there is one.
    #[must_use]
    pub fn agent_in(&self, pane: &Pane) -> Option<&Agent> {
        self.agents.iter().find(|agent| agent.pane_id == pane.id)
    }
}

/// Whether `text` has the shape of a workspace id, such as `wA` or `w1`.
pub(crate) fn is_workspace_id(text: &str) -> bool {
    text.strip_prefix('w').is_some_and(is_id_number)
}

/// Whether `text` has the shape of a tab or pane id, such as `wA:t1` or `wA:pH`.
fn is_tab_or_pane_id(text: &str) -> bool {
    text.split_once(':').is_some_and(|(workspace, own)| {
        is_workspace_id(workspace) && own.strip_prefix(['t', 'p']).is_some_and(is_id_number)
    })
}

/// Herdr counts in base 32 with the digits and the uppercase letters except
/// `I`, `L`, `O` and `U`.
fn is_id_number(text: &str) -> bool {
    !text.is_empty()
        && text.bytes().all(|b| {
            matches!(b, b'0'..=b'9' | b'A'..=b'Z') && !matches!(b, b'I' | b'L' | b'O' | b'U')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_recognized_by_their_shape() {
        for id in ["w1", "wA", "wF0", "wZ9"] {
            assert!(is_workspace_id(id), "{id}");
        }
        for text in [
            "", "w", "W1", "wa", "wI", "wL", "wO", "wU", "wA:t1", "xA", "w 1",
        ] {
            assert!(!is_workspace_id(text), "{text}");
        }
        for id in ["wA:t1", "wF:p4", "w1:pH", "wA:t10"] {
            assert!(is_tab_or_pane_id(id), "{id}");
        }
        for text in [
            "wA", "wA:", "wA:t", "wA:x1", "a:t1", "wA:t1:p1", "wA:th", "wU:t1", "wA:pU",
        ] {
            assert!(!is_tab_or_pane_id(text), "{text}");
        }
    }

    #[test]
    fn labels_that_are_not_names_count_as_missing() {
        let workspace = |label: Option<&str>| Workspace {
            id: "wA".into(),
            label: label.map(Into::into),
            worktree: None,
        };
        let tab = |label: Option<&str>| Tab {
            id: "wA:t1".into(),
            workspace_id: "wA".into(),
            label: label.map(Into::into),
        };
        let pane = |label: Option<&str>| Pane {
            id: "wA:p1".into(),
            workspace_id: "wA".into(),
            tab_id: "wA:t1".into(),
            cwd: None,
            label: label.map(Into::into),
        };

        for unlabeled in [None, Some("")] {
            assert_eq!(workspace(unlabeled).label(), None);
            assert_eq!(tab(unlabeled).label(), None);
            assert_eq!(pane(unlabeled).label(), None);
        }
        assert_eq!(workspace(Some("wB")).label(), None);
        assert_eq!(tab(Some("12")).label(), None);
        for id in ["wB:t2", "wB:p2"] {
            assert_eq!(tab(Some(id)).label(), None);
            assert_eq!(pane(Some(id)).label(), None);
        }

        // Each rule holds only for the kinds it can confuse.
        assert_eq!(workspace(Some("2")).label(), Some("2"));
        assert_eq!(pane(Some("2")).label(), Some("2"));
        assert_eq!(tab(Some("wB")).label(), Some("wB"));
        assert_eq!(tab(Some("2 b")).label(), Some("2 b"));
    }

    #[test]
    fn a_status_this_version_does_not_know_is_unknown() {
        for (json, status) in [
            ("\"blocked\"", AgentStatus::Blocked),
            ("\"dreaming\"", AgentStatus::Unknown),
        ] {
            assert_eq!(serde_json::from_str::<AgentStatus>(json).unwrap(), status);
        }
    }
}
