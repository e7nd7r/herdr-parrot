//! The configuration folder: what `init` and `rotate-token` write, and what
//! `serve` refuses to start with.

mod support;

use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::Path,
    process::{Output, Stdio},
};

use herdr_parrot::config::{ConfigDir, Settings};
use support::home::{Home, finish, token_in};

trait ServeChecks {
    fn assert_serve_refuses(&self, reason: &str);
    fn serve_log_until(&self, envs: &[(&str, &str)], marker: &str) -> String;
}

impl ServeChecks for Home {
    /// Asserts that `serve` exits with one line on stderr that mentions `reason`.
    fn assert_serve_refuses(&self, reason: &str) {
        assert_refused(&self.run(&["serve"]), reason);
    }

    /// Everything `serve` logs up to and including the line that contains
    /// `marker`, or all of it if the marker never comes.
    fn serve_log_until(&self, envs: &[(&str, &str)], marker: &str) -> String {
        let mut child = self
            .command(&["serve"])
            .env("HERDR_PARROT_LISTEN", "127.0.0.1:0")
            .envs(envs.iter().copied())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut log = String::new();
        let mut stderr = BufReader::new(child.stderr.take().unwrap());
        while !log.contains(marker) && stderr.read_line(&mut log).unwrap() > 0 {}
        let _ = child.kill();
        child.wait().unwrap();
        log
    }
}

fn assert_refused(output: &Output, reason: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "should have refused ({reason}): {stderr}"
    );
    assert!(stderr.contains(reason), "expected {reason:?} in {stderr:?}");
    assert_eq!(
        stderr.trim_end().lines().count(),
        1,
        "one-line message: {stderr:?}"
    );
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

// init

#[test]
fn init_creates_a_private_folder_and_credentials_and_prints_the_token() {
    let home = Home::new();
    let output = home.run(&["init"]);
    assert!(output.status.success(), "{output:?}");

    assert_eq!(names_in(&home.folder()), ["config.toml", "credentials"]);
    assert_eq!(mode(&home.folder()), 0o700);
    assert_eq!(mode(&home.credentials()), 0o600);
    assert_eq!(mode(&home.folder().join("config.toml")), 0o644);

    let token = token_in(&home.credentials());
    assert_eq!(token.len(), 64);
    assert!(
        token
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "{token}"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(&format!("Bearer {token}")), "{stdout}");
}

#[test]
fn init_refuses_a_second_run_and_keeps_the_token() {
    let home = Home::initialized();
    let before = fs::read(home.credentials()).unwrap();

    assert_refused(&home.run(&["init"]), "already exists");
    assert_eq!(fs::read(home.credentials()).unwrap(), before);
}

#[test]
fn init_tightens_an_existing_folder_and_keeps_its_config() {
    let home = Home::new();
    fs::create_dir_all(home.folder()).unwrap();
    set_mode(&home.folder(), 0o755);
    let config = home.folder().join("config.toml");
    fs::write(&config, "listen = \"127.0.0.1:9999\"\n").unwrap();

    assert!(home.run(&["init"]).status.success());

    assert_eq!(mode(&home.folder()), 0o700);
    assert_eq!(
        fs::read_to_string(config).unwrap(),
        "listen = \"127.0.0.1:9999\"\n"
    );
}

#[test]
fn default_config_file_holds_the_built_in_defaults() {
    let home = Home::initialized();
    assert_eq!(
        ConfigDir::new(home.folder()).load_settings().unwrap(),
        Settings::default()
    );
}

// rotate-token

#[test]
fn rotate_token_replaces_the_file_atomically() {
    let home = Home::initialized();
    let old = token_in(&home.credentials());
    let old_inode = fs::metadata(home.credentials()).unwrap().ino();

    let output = home.run(&["rotate-token"]);
    assert!(output.status.success(), "{output:?}");

    let new = token_in(&home.credentials());
    assert_ne!(new, old);
    assert!(String::from_utf8(output.stdout).unwrap().contains(&new));
    assert_eq!(mode(&home.credentials()), 0o600);
    // A new inode means a complete file was renamed into place, not rewritten.
    assert_ne!(fs::metadata(home.credentials()).unwrap().ino(), old_inode);
    assert_eq!(names_in(&home.folder()), ["config.toml", "credentials"]);
}

#[test]
fn rotate_token_replaces_a_link_instead_of_writing_through_it() {
    let home = Home::initialized();
    let outside = home.path().join("outside");
    fs::write(&outside, "untouched").unwrap();
    fs::remove_file(home.credentials()).unwrap();
    symlink(&outside, home.credentials()).unwrap();

    assert!(home.run(&["rotate-token"]).status.success());

    assert_eq!(fs::read_to_string(outside).unwrap(), "untouched");
    assert!(
        !fs::symlink_metadata(home.credentials())
            .unwrap()
            .is_symlink()
    );
}

#[test]
fn a_failed_write_leaves_no_temporary_file() {
    let home = Home::initialized();
    // A folder in the way makes the final rename fail.
    fs::remove_file(home.credentials()).unwrap();
    fs::create_dir(home.credentials()).unwrap();

    assert!(!home.run(&["rotate-token"]).status.success());
    assert_eq!(names_in(&home.folder()), ["config.toml", "credentials"]);
}

#[test]
fn rotate_token_still_prints_the_token_when_the_folder_cannot_be_synced() {
    let home = Home::initialized();
    let old = token_in(&home.credentials());
    // Files can be created and renamed in a folder without read permission, but
    // it cannot be opened, so only the final sync fails.
    set_mode(&home.folder(), 0o300);
    let output = home.run(&["rotate-token"]);
    set_mode(&home.folder(), 0o700);

    assert!(output.status.success(), "{output:?}");
    let new = token_in(&home.credentials());
    assert_ne!(new, old);
    assert!(String::from_utf8_lossy(&output.stdout).contains(&new));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("WARN") && !stderr.contains(&new),
        "{stderr}"
    );
}

#[test]
fn rotate_token_without_credentials_points_to_init() {
    assert_refused(&Home::new().run(&["rotate-token"]), "herdr-parrot init");
}

// serve's startup checks

#[test]
fn serve_refuses_missing_credentials() {
    Home::new().assert_serve_refuses("herdr-parrot init");
    let home = Home::initialized();
    fs::remove_file(home.credentials()).unwrap();
    home.assert_serve_refuses("herdr-parrot init");
}

#[test]
fn serve_refuses_an_empty_token() {
    let home = Home::initialized();
    for content in ["token = \"\"\n", "token = \" \\t \"\n"] {
        fs::write(home.credentials(), content).unwrap();
        home.assert_serve_refuses("empty token");
    }
}

#[test]
fn serve_refuses_unparsable_credentials_without_quoting_them() {
    let home = Home::initialized();
    fs::write(home.credentials(), "token = \"SECRET\n").unwrap();
    let output = home.run(&["serve"]);
    assert_refused(&output, "credentials");
    assert!(!String::from_utf8_lossy(&output.stderr).contains("SECRET"));
}

#[test]
fn serve_refuses_credentials_open_to_group_or_others() {
    let home = Home::initialized();
    for loose in [0o640, 0o620, 0o604, 0o602] {
        set_mode(&home.credentials(), loose);
        home.assert_serve_refuses("chmod 600");
    }
}

#[test]
fn serve_refuses_a_folder_that_is_not_0700() {
    let home = Home::initialized();
    for wrong in [0o755, 0o710, 0o500] {
        set_mode(&home.folder(), wrong);
        home.assert_serve_refuses("chmod 700");
    }
    set_mode(&home.folder(), 0o700);
}

#[test]
fn serve_refuses_a_non_loopback_address_and_the_environment_beats_the_file() {
    let home = Home::initialized();
    let config = home.folder().join("config.toml");
    fs::write(&config, "listen = \"0.0.0.0:8787\"\n").unwrap();
    home.assert_serve_refuses("loopback");

    fs::write(&config, "listen = \"127.0.0.1:8787\"\n").unwrap();
    let output = finish(
        home.command(&["serve"])
            .env("HERDR_PARROT_LISTEN", "0.0.0.0:0"),
    );
    assert_refused(&output, "loopback");
}

#[test]
fn serve_refuses_a_public_url_that_is_not_a_bare_https_origin() {
    let home = Home::initialized();
    for bad in [
        "http://parrot.example.com",
        "parrot.example.com",
        "https://parrot.example.com/mcp",
        "https://parrot.example.com?a=b",
        "https://parrot.example.com#a",
        "https://user@parrot.example.com",
    ] {
        let output = finish(home.command(&["serve"]).env("HERDR_PARROT_PUBLIC_URL", bad));
        assert_refused(&output, "public_url");
    }
}

#[test]
fn serve_refuses_an_allowed_host_that_could_never_match() {
    let home = Home::initialized();
    for bad in ["https://parrot.example.com", "parrot.example.com/mcp", ""] {
        fs::write(
            home.folder().join("config.toml"),
            format!("allowed_hosts = [{bad:?}]\n"),
        )
        .unwrap();
        home.assert_serve_refuses("allowed_hosts");
    }
}

#[test]
fn serve_refuses_limits_of_zero() {
    let home = Home::initialized();
    for setting in ["tool_deadline_secs", "herdr_max_reply_mb"] {
        fs::write(
            home.folder().join("config.toml"),
            format!("{setting} = 0\n"),
        )
        .unwrap();
        home.assert_serve_refuses(&format!("{setting} must be at least 1"));
    }
}

#[test]
fn serve_warns_only_when_no_public_host_is_configured() {
    const WARNING: &str = "every request through a tunnel will be rejected";
    let home = Home::initialized();
    // "listening" is logged after the warnings, so it bounds the search.
    let log = home.serve_log_until(&[], "listening");
    assert!(log.contains(WARNING) && log.contains("WARN"), "{log}");

    for configured in [
        ("HERDR_PARROT_PUBLIC_URL", "https://parrot.example.com"),
        ("HERDR_PARROT_ALLOWED_HOSTS", "[parrot.example.com]"),
    ] {
        let log = home.serve_log_until(&[configured], "listening");
        assert!(log.contains("listening") && !log.contains(WARNING), "{log}");
    }
}
