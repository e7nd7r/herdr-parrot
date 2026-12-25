//! What the workspace tools may do on this machine: where new things may start
//! and how many panes may exist.

use std::path::{Path, PathBuf};

/// Limits the workspace tools apply, built once from the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspacePolicy {
    /// Folders new workspaces, tabs and panes may start in, absolute.
    pub roots: Vec<PathBuf>,
    /// Folders inside `roots` they may not start in, absolute. A denied folder
    /// wins over an allowed root.
    pub denied: Vec<PathBuf>,
    /// Most panes Herdr may hold before `create` refuses to add another.
    pub max_panes: usize,
}

impl Default for WorkspacePolicy {
    /// The home folder as the only root, its `.ssh` denied, at most 128 panes.
    fn default() -> Self {
        Self::for_home(std::env::home_dir())
    }
}

impl WorkspacePolicy {
    /// Without a home folder nothing is allowed. An empty path must not stand in
    /// for it: every path starts with that one.
    fn for_home(home: Option<PathBuf>) -> Self {
        let home = home.filter(|home| home.is_absolute());
        Self {
            denied: home.iter().map(|home| home.join(".ssh")).collect(),
            roots: home.into_iter().collect(),
            max_panes: 128,
        }
    }

    /// Whether something may start in `folder`, which must be canonical.
    ///
    /// The lists are resolved on every check, not once: a folder in them may be
    /// created, or become a link, while Parrot runs.
    pub(super) async fn allows(&self, folder: &Path) -> bool {
        is_within_any(folder, &self.roots).await && !is_within_any(folder, &self.denied).await
    }
}

async fn is_within_any(folder: &Path, list: &[PathBuf]) -> bool {
    for entry in list {
        let real = tokio::fs::canonicalize(entry).await;
        if folder.starts_with(real.as_ref().unwrap_or(entry)) {
            return true;
        }
    }
    false
}

/// `path` with a leading `~` replaced by `home`. `None` when it needs a home
/// folder and there is none, or names another user's, which is not looked up.
pub(crate) fn expand_home(path: &str, home: Option<&Path>) -> Option<PathBuf> {
    match path.strip_prefix('~') {
        None => Some(path.into()),
        Some("") => home.map(Path::to_owned),
        Some(rest) => {
            let rest = rest.strip_prefix('/')?;
            // Joining an absolute path would replace the home folder.
            home.map(|home| home.join(rest.trim_start_matches('/')))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn without_a_home_folder_nothing_is_allowed() {
        for home in [None, Some(PathBuf::new())] {
            let policy = WorkspacePolicy::for_home(home);
            assert!(!policy.allows(Path::new("/")).await);
            assert!(!policy.allows(Path::new("/tmp")).await);
        }
        let policy = WorkspacePolicy::for_home(Some("/home/polly".into()));
        assert!(policy.allows(Path::new("/home/polly/x")).await);
        assert!(!policy.allows(Path::new("/home/polly/.ssh")).await);
    }

    #[test]
    fn only_a_leading_tilde_is_expanded() {
        let home = Some(Path::new("/home/polly"));
        for (path, expanded) in [
            ("~", Some("/home/polly")),
            ("~/repos/x", Some("/home/polly/repos/x")),
            ("~//etc", Some("/home/polly/etc")),
            ("~other/x", None),
            ("/tmp/~/x", Some("/tmp/~/x")),
            ("repos/x", Some("repos/x")),
            ("", Some("")),
        ] {
            assert_eq!(expand_home(path, home), expanded.map(PathBuf::from));
        }
        assert_eq!(expand_home("~/x", None), None);
    }
}
