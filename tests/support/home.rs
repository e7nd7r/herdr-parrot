//! A throwaway home folder and the real binary running in it.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use super::TempDir;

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

    /// The credentials file.
    pub fn credentials(&self) -> PathBuf {
        self.folder().join("credentials")
    }

    /// The binary with `args`, not started yet.
    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_herdr-parrot"));
        // A clean environment keeps the developer's own settings and Herdr out.
        command
            .env_clear()
            .env("HOME", self.0.path())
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

/// The token stored in `credentials`.
pub fn token_in(credentials: &Path) -> String {
    let text = fs::read_to_string(credentials).unwrap();
    let table: toml::Table = text.parse().unwrap();
    table["token"].as_str().unwrap().to_owned()
}
