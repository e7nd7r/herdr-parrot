//! Stand-in for operating systems without a finder.

use std::path::PathBuf;

use super::{DiscoveryError, SocketFinder};

/// Reports every query as unsupported.
#[derive(Debug, Clone, Copy)]
pub struct UnsupportedFinder;

impl SocketFinder for UnsupportedFinder {
    fn child_pids(&self, _pid: u32) -> Result<Vec<u32>, DiscoveryError> {
        Err(DiscoveryError::Unsupported)
    }

    fn listening_sockets(&self, _pid: u32) -> Result<Vec<PathBuf>, DiscoveryError> {
        Err(DiscoveryError::Unsupported)
    }
}
