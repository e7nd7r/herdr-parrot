//! Where something new starts.
//!
//! Parrot always tells Herdr the folder: left to itself, Herdr may pick the
//! home folder or a fixed one, depending on its settings.

use std::path::{Component, Path};

use crate::{
    herdr::{Snapshot, Workspace},
    mcp::ToolError,
    speech,
};

/// The folder the user gave, with a leading `~` expanded.
pub(super) async fn given(path: &str) -> Result<String, ToolError> {
    let path = expand(path, std::env::home_dir().as_deref());
    // Parrot and Herdr run in different folders, so a relative path would mean
    // one thing here and another there.
    if !Path::new(&path).is_absolute() {
        return Err(ToolError::Refused(speech::FULL_FOLDER.into()));
    }
    let is_folder = tokio::fs::metadata(&path).await.is_ok_and(|m| m.is_dir());
    if !is_folder {
        return Err(ToolError::Refused(missing(Path::new(&path))));
    }
    Ok(path)
}

/// The folder of the workspace's first pane.
pub(super) fn of_workspace(
    snapshot: &Snapshot,
    workspace: &Workspace,
) -> Result<String, ToolError> {
    snapshot
        .tabs_of(workspace)
        .next()
        .and_then(|tab| snapshot.panes_of(tab).next())
        .and_then(|pane| pane.cwd.clone())
        .filter(|cwd| !cwd.is_empty())
        .ok_or_else(|| {
            let whose = workspace.label().unwrap_or("that workspace");
            ToolError::Refused(format!(
                "I can't tell {whose}'s folder; tell me which folder to use."
            ))
        })
}

fn expand(path: &str, home: Option<&Path>) -> String {
    match (path.strip_prefix('~'), home.and_then(Path::to_str)) {
        // `~name` is another user's home, which is not looked up.
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            format!("{home}{rest}")
        }
        _ => path.to_owned(),
    }
}

/// Names the folder by its last two components: a whole path is hard to follow
/// when it is read aloud.
fn missing(path: &Path) -> String {
    let names: Vec<_> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(name) => Some(name.to_string_lossy()),
            _ => None,
        })
        .collect();
    match names.as_slice() {
        [.., parent, name] => format!("There's no folder called {name} under {parent}."),
        [name] => format!("There's no folder called {name}."),
        [] => "There's no such folder.".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_leading_tilde_is_expanded() {
        let home = Some(Path::new("/home/polly"));
        for (path, expanded) in [
            ("~", "/home/polly"),
            ("~/repos/x", "/home/polly/repos/x"),
            ("~other/x", "~other/x"),
            ("/tmp/~/x", "/tmp/~/x"),
            ("repos/x", "repos/x"),
            ("", ""),
        ] {
            assert_eq!(expand(path, home), expanded);
        }
        assert_eq!(expand("~/x", None), "~/x");
    }

    #[test]
    fn a_missing_folder_is_named_by_its_last_two_components() {
        for (path, sentence) in [
            (
                "/home/polly/repos/pergamini/",
                "There's no folder called pergamini under repos.",
            ),
            ("/repos", "There's no folder called repos."),
        ] {
            assert_eq!(missing(Path::new(path)), sentence);
        }
    }
}
