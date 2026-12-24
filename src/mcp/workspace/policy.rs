//! What the workspace tools may do on this machine: where new things may start
//! and how many panes may exist.

use std::path::PathBuf;

/// Limits the workspace tools apply, built once from the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspacePolicy {
    /// Folders new workspaces, tabs and panes may start in, canonical.
    pub roots: Vec<PathBuf>,
    /// Folders inside `roots` they may not start in, canonical. A denied folder
    /// wins over an allowed root.
    pub denied: Vec<PathBuf>,
    /// Most panes Herdr may hold before `create` refuses to add another.
    pub max_panes: usize,
}

impl Default for WorkspacePolicy {
    /// The home folder as the only root, its `.ssh` denied, at most 128 panes.
    fn default() -> Self {
        let home = std::env::home_dir().unwrap_or_default();
        Self {
            denied: vec![home.join(".ssh")],
            roots: vec![home],
            max_panes: 128,
        }
    }
}
