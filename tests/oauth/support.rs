//! Shared helpers: a private temporary state folder and the server identity.

use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
};

use herdr_parrot::oauth::access::ServerIdentity;

pub const NOW: u64 = 1_800_000_000;
pub const CLIENT: &str = "https://claude.ai/oauth/claude-code-client-metadata";

pub fn identity() -> ServerIdentity {
    ServerIdentity::from_public_url("https://laptop.example.ts.net")
}

/// A fresh 0700 folder, removed on drop.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "oauth-test-{}-{:016x}",
            std::process::id(),
            getrandom::u64().unwrap()
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    pub fn read(&self, name: &str) -> String {
        fs::read_to_string(self.file(name)).unwrap()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = chmod(&self.0, 0o700);
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn chmod(path: &Path, mode: u32) -> std::io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

pub fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}
