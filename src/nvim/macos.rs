//! Process queries on macOS.

use std::{io, path::PathBuf};

use super::{DiscoveryError, SocketFinder, absolute_unique, empty_if_unreadable};

/// Asks macOS through `herdr-parrot-macos`.
#[derive(Debug, Clone, Copy)]
pub struct MacSocketFinder;

impl SocketFinder for MacSocketFinder {
    fn child_pids(&self, pid: u32) -> Result<Vec<u32>, DiscoveryError> {
        query(herdr_parrot_macos::child_pids(pid))
    }

    fn listening_sockets(&self, pid: u32) -> Result<Vec<PathBuf>, DiscoveryError> {
        let paths = query(herdr_parrot_macos::listening_unix_sockets(pid))?;
        if paths.is_empty() {
            return Ok(paths);
        }
        let cwd = herdr_parrot_macos::cwd(pid).ok();
        Ok(absolute_unique(paths, cwd.as_deref()))
    }
}

fn query<T: Default>(result: io::Result<T>) -> Result<T, DiscoveryError> {
    empty_if_unreadable(result).map_err(|e| DiscoveryError::Os(e.to_string()))
}
