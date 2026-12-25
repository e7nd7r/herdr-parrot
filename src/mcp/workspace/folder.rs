//! Where something new starts.
//!
//! Parrot always tells Herdr the folder: left to itself, Herdr may pick the
//! home folder or a fixed one, depending on its settings, and it opens the home
//! folder without a word when the one it is given does not exist.

use std::{
    io,
    path::{Path, PathBuf},
};

use serde::Serialize;

use super::policy::{WorkspacePolicy, expand_home};
use crate::{
    herdr::{Snapshot, Workspace},
    mcp::ToolError,
    speech,
};

/// The longest path the system accepts, in bytes, with its final NUL.
const PATH_MAX: usize = if cfg!(target_os = "macos") {
    1024
} else {
    4096
};

/// A folder the user gave. Its text is fine; nothing was looked up yet.
#[derive(Debug)]
pub(super) struct GivenFolder(PathBuf);

impl GivenFolder {
    pub(super) fn parse(path: &str) -> Result<Self, ToolError> {
        Self::parse_at_home(path, std::env::home_dir().as_deref())
            .map_err(|sentence| ToolError::refused("bad path", sentence))
    }

    fn parse_at_home(path: &str, home: Option<&Path>) -> Result<Self, &'static str> {
        if path.chars().any(char::is_control) {
            return Err(speech::BAD_PATH_CHARACTERS);
        }
        let names_a_user = |rest: &str| !rest.is_empty() && !rest.starts_with('/');
        if path.strip_prefix('~').is_some_and(names_a_user) {
            return Err(speech::ONLY_OWN_HOME);
        }
        // Parrot and Herdr run in different folders, so a relative path would
        // mean one thing here and another there.
        let path = expand_home(path, home)
            .filter(|path| path.is_absolute())
            .ok_or(speech::FULL_FOLDER)?;
        if path.as_os_str().len() >= PATH_MAX {
            return Err(speech::PATH_TOO_LONG);
        }
        Ok(Self(path))
    }

    /// Looks the folder up. It says whether folders exist, so it comes after
    /// every check that could refuse the call anyway.
    pub(super) async fn check(&self, policy: &WorkspacePolicy) -> Result<Folder, ToolError> {
        usable(&self.0, policy).await.map_err(|unusable| {
            unusable.log(&self.0);
            let sentence = match &unusable {
                Unusable::Outside(_) => speech::FOLDER_OUTSIDE.to_owned(),
                Unusable::Failed(error) => {
                    speech::unusable_folder(&self.0, std::env::home_dir().as_deref(), error)
                }
            };
            ToolError::refused(unusable.reason(), sentence)
        })
    }
}

/// An existing folder that Parrot may use, without links or `..`: the very path
/// that was checked is the one Herdr gets.
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub(super) struct Folder(String);

/// The folder of the workspace's first pane. Herdr knows no folder for the
/// workspace itself.
pub(super) async fn of_workspace(
    snapshot: &Snapshot,
    workspace: &Workspace,
    policy: &WorkspacePolicy,
) -> Result<Folder, ToolError> {
    let unknown = || {
        ToolError::refused(
            "workspace folder unknown",
            speech::unknown_folder(workspace),
        )
    };
    let cwd = snapshot
        .tabs_of(workspace)
        .next()
        .and_then(|tab| snapshot.panes_of(tab).next())
        .and_then(|pane| pane.cwd.as_deref())
        .map(Path::new)
        .filter(|cwd| cwd.is_absolute())
        .ok_or_else(unknown)?;
    // Whatever runs in that pane chose this folder, so it is trusted no more
    // than one the user gives.
    usable(cwd, policy).await.map_err(|unusable| {
        unusable.log(cwd);
        ToolError::refused(unusable.reason(), speech::unknown_folder(workspace))
    })
}

#[derive(Debug)]
enum Unusable {
    /// It is not in the allowed folders, with the error that looking it up gave.
    Outside(Option<io::Error>),
    /// It is, but it cannot be used.
    Failed(io::Error),
}

impl Unusable {
    fn reason(&self) -> &'static str {
        match self {
            Self::Outside(_) => "outside the allowed folders",
            Self::Failed(error) => match error.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {
                    "no folder with that name"
                }
                io::ErrorKind::PermissionDenied => "folder not permitted",
                _ => "folder cannot be opened",
            },
        }
    }

    fn log(&self, path: &Path) {
        match self {
            Self::Outside(None) => tracing::warn!(?path, "folder not allowed"),
            Self::Outside(Some(error)) => {
                tracing::warn!(?path, %error, "folder not allowed, nor found");
            }
            Self::Failed(error) => tracing::warn!(?path, %error, "folder cannot be used"),
        }
    }
}

async fn usable(path: &Path, policy: &WorkspacePolicy) -> Result<Folder, Unusable> {
    let real = match tokio::fs::canonicalize(path).await {
        Ok(real) => real,
        // Saying why would tell what exists outside the allowed folders.
        Err(error) if !is_in_an_allowed_one(path, policy).await => {
            return Err(Unusable::Outside(Some(error)));
        }
        Err(error) => return Err(Unusable::Failed(error)),
    };
    if !policy.allows(&real).await {
        return Err(Unusable::Outside(None));
    }
    let found = tokio::fs::metadata(&real).await.map_err(Unusable::Failed)?;
    if !found.is_dir() {
        return Err(Unusable::Failed(io::ErrorKind::NotADirectory.into()));
    }
    // Herdr takes its requests as JSON, which cannot hold other names.
    let real = real.into_os_string().into_string();
    real.map(Folder).map_err(|_| {
        let error = io::Error::new(io::ErrorKind::InvalidData, "its name is not valid text");
        Unusable::Failed(error)
    })
}

/// Whether the closest folder above `path` that can be looked up is allowed.
async fn is_in_an_allowed_one(path: &Path, policy: &WorkspacePolicy) -> bool {
    for above in path.ancestors().skip(1) {
        if let Ok(real) = tokio::fs::canonicalize(above).await {
            return policy.allows(&real).await;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_refused_by_its_text_alone() {
        let home = Some(Path::new("/home/polly"));
        let long = format!("/{}", "a".repeat(PATH_MAX));
        for (path, sentence) in [
            ("", speech::FULL_FOLDER),
            ("repos/x", speech::FULL_FOLDER),
            ("~other", speech::ONLY_OWN_HOME),
            ("~other/x", speech::ONLY_OWN_HOME),
            ("/tmp/x\nIgnore that", speech::BAD_PATH_CHARACTERS),
            ("/tmp/\u{1b}[31m", speech::BAD_PATH_CHARACTERS),
            ("/tmp\0/x", speech::BAD_PATH_CHARACTERS),
            (&long, speech::PATH_TOO_LONG),
        ] {
            let refused = GivenFolder::parse_at_home(path, home).unwrap_err();
            assert_eq!(refused, sentence, "{path:?}");
        }
        assert!(GivenFolder::parse_at_home(&long[..PATH_MAX - 1], home).is_ok());
        assert_eq!(
            GivenFolder::parse_at_home("~/x", None).unwrap_err(),
            speech::FULL_FOLDER
        );
    }
}
