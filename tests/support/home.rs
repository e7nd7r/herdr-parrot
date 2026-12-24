//! A throwaway home folder and the real binary running in it.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use herdr_parrot::oauth::{
    access::{self, AccessClaims, ServerIdentity, SigningKey},
    unix_now,
};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::TempDir;

/// The public URL every command runs with.
pub const PUBLIC_URL: &str = "https://laptop.example.ts.net";
/// A client that has signed in.
pub const CLIENT: &str = "https://claude.ai/oauth/claude-code-client-metadata";

/// A home folder whose `.config/herdr-parrot` the binary uses.
pub struct Home(TempDir);

impl Home {
    /// An empty home folder.
    pub fn new() -> Self {
        Self(TempDir::new().unwrap())
    }

    /// A home folder after `herdr-parrot init`.
    pub fn initialized() -> Self {
        let home = Self::new();
        let output = home.run(&["init"]);
        assert!(output.status.success(), "{output:?}");
        home
    }

    /// Parrot's configuration folder.
    pub fn folder(&self) -> PathBuf {
        self.0.path().join(".config/herdr-parrot")
    }

    /// The file `name` in the configuration folder.
    pub fn file(&self, name: &str) -> PathBuf {
        self.folder().join(name)
    }

    /// The content of [`Home::file`].
    pub fn read(&self, name: &str) -> String {
        fs::read_to_string(self.file(name)).unwrap()
    }

    /// An access token as `serve` issues them, signed with the current key.
    pub fn access_token(&self) -> String {
        let key = SigningKey::from_hex(self.read("signing.key").trim()).unwrap();
        let identity = ServerIdentity::from_public_url(PUBLIC_URL);
        access::sign(&key, &AccessClaims::new(&identity, CLIENT, unix_now()))
    }

    /// Makes `token` the only refresh token.
    pub fn write_refresh_token(&self, token: &str) {
        self.write_refresh_entry(token, unix_now() + 3600);
    }

    /// Makes an expired token the only refresh token.
    pub fn write_expired_refresh_token(&self) {
        self.write_refresh_entry("expired", unix_now() - 1);
    }

    fn write_refresh_entry(&self, token: &str, expires_at: u64) {
        let sha256 = Sha256::digest(token)
            .iter()
            .fold(String::new(), |hex, byte| format!("{hex}{byte:02x}"));
        let tokens = json!({ "refresh_tokens": [{
            "sha256": sha256,
            "family": "0".repeat(32),
            "client_id": CLIENT,
            "expires_at": expires_at,
            "rotated": false,
        }] });
        fs::write(self.file("tokens.json"), tokens.to_string()).unwrap();
    }

    /// The binary with `args`, not started yet.
    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_herdr-parrot"));
        // A clean environment keeps the developer's own settings and Herdr out.
        command
            .env_clear()
            .env("HOME", self.0.path())
            .env("HERDR_PARROT_PUBLIC_URL", PUBLIC_URL)
            .args(args)
            .stdin(Stdio::null());
        command
    }

    /// Runs the binary with `args` to its end.
    pub fn run(&self, args: &[&str]) -> Output {
        finish(&mut self.command(args))
    }

    /// The home folder itself.
    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

/// Runs `command` to its end, which must come soon: a `serve` that should have
/// refused would otherwise run, and block the test, forever.
pub fn finish(command: &mut Command) -> Output {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            child.kill().unwrap();
            let output = child.wait_with_output().unwrap();
            panic!("still running after 10 s: {output:?}");
        }
        thread::sleep(Duration::from_millis(5));
    }
    child.wait_with_output().unwrap()
}
