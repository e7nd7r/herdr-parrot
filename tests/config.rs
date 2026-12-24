//! The configuration folder: what `init` and `auth revoke` write, and what
//! `serve` refuses to start with.

mod support;

use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    process::{Output, Stdio},
};

use herdr_parrot::{
    config::{ConfigDir, Settings},
    mcp::WorkspacePolicy,
};
use support::home::{Home, PUBLIC_URL, finish};

trait ServeChecks {
    fn assert_serve_refuses(&self, reason: &str);
}

impl ServeChecks for Home {
    /// Asserts that `serve` exits with one line on stderr that mentions `reason`.
    fn assert_serve_refuses(&self, reason: &str) {
        assert_refused(&self.run(&["serve"]), reason);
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

const FILES: [&str; 4] = ["config.toml", "signing.key", "state.lock", "tokens.json"];

#[test]
fn init_creates_a_private_folder_and_the_state_files() {
    let home = Home::new();
    let output = home.run(&["init"]);
    assert!(output.status.success(), "{output:?}");

    assert_eq!(names_in(&home.folder()), FILES);
    assert_eq!(mode(&home.folder()), 0o700);
    assert_eq!(mode(&home.file("config.toml")), 0o644);
    for secret in ["signing.key", "tokens.json"] {
        assert_eq!(mode(&home.file(secret)), 0o600);
    }
    // There is nothing to paste any more, so nothing secret is printed.
    let key = home.read("signing.key");
    assert!(
        !String::from_utf8(output.stdout)
            .unwrap()
            .contains(key.trim())
    );
}

#[test]
fn init_refuses_a_second_run_and_keeps_the_state() {
    let home = Home::initialized();
    let before = home.read("signing.key");
    assert_refused(&home.run(&["init"]), "init --force");
    assert_eq!(home.read("signing.key"), before);
}

#[test]
fn init_force_replaces_the_state_and_deletes_credentials() {
    let home = Home::initialized();
    let before = home.read("signing.key");
    fs::write(home.file("credentials"), "token = \"old\"\n").unwrap();
    home.assert_serve_refuses("herdr-parrot init --force");

    let output = home.run(&["init", "--force"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(names_in(&home.folder()), FILES);
    assert_ne!(home.read("signing.key"), before);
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

// auth

#[test]
fn auth_revoke_without_a_server_rotates_the_key_and_empties_the_tokens() {
    let home = Home::initialized();
    let key = home.read("signing.key");
    let empty = home.read("tokens.json");
    home.write_refresh_token("some token");
    let old_inode = fs::metadata(home.file("tokens.json")).unwrap().ino();

    let output = home.run(&["auth", "revoke"]);
    assert!(output.status.success(), "{output:?}");

    assert_ne!(home.read("signing.key"), key);
    assert_eq!(home.read("tokens.json"), empty);
    // A new inode means a complete file was renamed into place, not rewritten.
    assert_ne!(
        fs::metadata(home.file("tokens.json")).unwrap().ino(),
        old_inode
    );
    assert_eq!(names_in(&home.folder()), FILES);
}

#[test]
fn auth_revoke_succeeds_with_a_warning_when_the_folder_cannot_be_synced() {
    let home = Home::initialized();
    let key = home.read("signing.key");
    // Files can be created and renamed in a folder without read permission, but
    // it cannot be opened, so only the final sync fails.
    set_mode(&home.folder(), 0o300);
    let output = home.run(&["auth", "revoke"]);
    set_mode(&home.folder(), 0o700);

    assert!(output.status.success(), "{output:?}");
    assert_ne!(home.read("signing.key"), key);
    assert!(String::from_utf8_lossy(&output.stderr).contains("WARN"));
}

#[test]
fn auth_revoke_without_state_points_to_init() {
    assert_refused(&Home::new().run(&["auth", "revoke"]), "herdr-parrot init");
    let home = Home::new();
    fs::create_dir_all(home.folder()).unwrap();
    assert_refused(&home.run(&["auth", "revoke"]), "herdr-parrot init");
}

#[test]
fn auth_code_without_a_server_says_to_start_it() {
    let refused = "start it with `herdr-parrot serve`";
    assert_refused(&Home::new().run(&["auth", "code"]), refused);
    assert_refused(&Home::initialized().run(&["auth", "code"]), refused);
}

#[test]
fn rotate_token_is_gone() {
    assert!(!Home::initialized().run(&["rotate-token"]).status.success());
}

// serve's startup checks

#[test]
fn serve_refuses_missing_state() {
    Home::new().assert_serve_refuses("run `herdr-parrot init`");
    let home = Home::initialized();
    fs::remove_file(home.file("signing.key")).unwrap();
    home.assert_serve_refuses("run `herdr-parrot init --force`");
    fs::remove_file(home.file("tokens.json")).unwrap();
    home.assert_serve_refuses("run `herdr-parrot init`");
}

#[test]
fn serve_refuses_malformed_state_without_quoting_it() {
    for name in ["signing.key", "tokens.json"] {
        let home = Home::initialized();
        fs::write(home.file(name), "SECRET").unwrap();
        let output = home.run(&["serve"]);
        assert_refused(&output, name);
        assert!(!String::from_utf8_lossy(&output.stderr).contains("SECRET"));
    }
}

#[test]
fn serve_refuses_state_open_to_group_or_others() {
    for name in ["signing.key", "tokens.json"] {
        let home = Home::initialized();
        for loose in [0o640, 0o620, 0o604, 0o602] {
            set_mode(&home.file(name), loose);
            home.assert_serve_refuses("chmod 600");
        }
    }
}

#[test]
fn serve_refuses_a_folder_open_to_others_or_closed_to_its_owner() {
    let home = Home::initialized();
    // Nobody else can reach a 0500 folder, but the control socket cannot be
    // created in it either.
    for wrong in [0o755, 0o710, 0o500] {
        set_mode(&home.folder(), wrong);
        home.assert_serve_refuses("chmod 700");
    }
    set_mode(&home.folder(), 0o700);
}

#[test]
fn serve_refuses_to_start_without_a_public_url() {
    let home = Home::initialized();
    let output = finish(
        home.command(&["serve"])
            .env_remove("HERDR_PARROT_PUBLIC_URL"),
    );
    assert_refused(&output, "public_url is not set");
}

#[test]
fn serve_refuses_a_client_host_that_could_never_match() {
    let home = Home::initialized();
    for bad in ["https://claude.ai", "claude.ai/x", ""] {
        let config = format!("oauth_client_hosts = [{bad:?}]\n");
        fs::write(home.file("config.toml"), config).unwrap();
        home.assert_serve_refuses("oauth_client_hosts");
    }
}

#[test]
fn serve_prunes_expired_refresh_tokens_and_a_second_one_is_refused() {
    let home = Home::initialized();
    home.write_expired_refresh_token();
    let mut child = home
        .command(&["serve"])
        .env("HERDR_PARROT_LISTEN", "127.0.0.1:0")
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut log = String::new();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    while !log.contains("listening") && stderr.read_line(&mut log).unwrap() > 0 {}
    let tokens = home.read("tokens.json");
    let second = home.run(&["serve"]);
    let forced = home.run(&["init", "--force"]);
    let _ = child.kill();
    child.wait().unwrap();

    assert!(log.contains("listening"), "{log}");
    assert_eq!(tokens.trim(), r#"{"refresh_tokens":[]}"#);
    assert_refused(&second, "state.lock");
    assert_refused(&forced, "state.lock");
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
    for setting in ["tool_deadline_secs", "herdr_max_reply_mb", "max_panes"] {
        fs::write(
            home.folder().join("config.toml"),
            format!("{setting} = 0\n"),
        )
        .unwrap();
        home.assert_serve_refuses(&format!("{setting} must be at least 1"));
    }
}

#[test]
fn serve_refuses_a_folder_list_that_could_protect_nothing() {
    let home = Home::initialized();
    for setting in ["workspace_roots", "workspace_denied"] {
        for bad in ["repos", "", "~other/x"] {
            fs::write(
                home.folder().join("config.toml"),
                format!("{setting} = [{bad:?}]\n"),
            )
            .unwrap();
            home.assert_serve_refuses(setting);
        }
    }
}

#[test]
fn the_folder_and_pane_limits_come_from_the_settings() {
    assert_eq!(
        Settings::default().workspace_policy().unwrap(),
        WorkspacePolicy::default()
    );
    let settings = Settings {
        workspace_roots: vec!["/srv".into(), "~/repos".into()],
        workspace_denied: Vec::new(),
        max_panes: 3,
        ..Settings::default()
    };
    assert_eq!(
        settings.workspace_policy().unwrap(),
        WorkspacePolicy {
            roots: vec!["/srv".into(), std::env::home_dir().unwrap().join("repos")],
            denied: Vec::new(),
            max_panes: 3,
        }
    );
}

#[test]
fn public_origin_is_the_normal_form_of_public_url() {
    for written in [
        PUBLIC_URL,
        "https://laptop.example.ts.net/",
        "https://Laptop.example.ts.net:443",
    ] {
        let settings = Settings {
            public_url: Some(written.into()),
            ..Settings::default()
        };
        assert_eq!(settings.public_origin().unwrap(), PUBLIC_URL, "{written}");
    }
    let settings = Settings {
        public_url: Some("https://laptop.example.ts.net:8443".into()),
        ..Settings::default()
    };
    assert_eq!(
        settings.public_origin().unwrap(),
        "https://laptop.example.ts.net:8443"
    );
}
