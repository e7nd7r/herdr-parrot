//! Finds real Neovims. Needs `nvim` and `script` on the `PATH`:
//! `cargo test --test nvim_discovery -- --ignored`
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::{
    fs,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{self, Child, Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use herdr_parrot::nvim::{SocketFinder, default_finder, find_nvim_socket};

const NVIM: &str = "nvim -u NONE -i NONE -n";
const HEADLESS: &str = "nvim -u NONE -i NONE -n --headless";

/// A shell running a command in its own temporary directory, like a pane.
struct Pane {
    shell: Child,
    dir: PathBuf,
}

impl Pane {
    fn run(name: &str, command: &str) -> Self {
        // Canonical, because Neovim reports its working directory that way.
        let dir = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("parrot-pane-{name}-{}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        let shell = Command::new("sh")
            // The trailing command stops the shell from replacing itself.
            .args(["-c", &format!("{command}; :")])
            .current_dir(&dir)
            .env("TERM", "xterm")
            // Kept open: end of input would close a terminal Neovim.
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Self { shell, dir }
    }

    async fn find(&self) -> Option<PathBuf> {
        let budget = Duration::from_millis(800);
        find_nvim_socket(self.shell.id(), Arc::new(default_finder()), budget)
            .await
            .unwrap()
    }

    /// Retries while Neovim is still starting.
    async fn wait_for_socket(&self) -> PathBuf {
        let start = Instant::now();
        loop {
            if let Some(path) = self.find().await {
                return path;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "no socket found");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        // Collected first: once a parent dies its children are reparented.
        let mut pids = vec![self.shell.id()];
        let mut next = 0;
        while let Some(&pid) = pids.get(next) {
            pids.extend(default_finder().child_pids(pid).unwrap_or_default());
            next += 1;
        }
        let _ = Command::new("kill")
            .arg("-9")
            .args(pids.iter().map(ToString::to_string))
            .stderr(Stdio::null())
            .status();
        let _ = self.shell.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn remote_expr(socket: &Path, expression: &str) -> String {
    let output = Command::new("nvim")
        .arg("--server")
        .arg(socket)
        .args(["--remote-expr", expression])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8([output.stdout, output.stderr].concat()).unwrap()
}

fn assert_in_serverlist(socket: &Path) {
    let servers = remote_expr(
        socket,
        r#"join(map(serverlist(), 'fnamemodify(v:val, ":p")'), "\n")"#,
    );
    assert!(
        servers.lines().any(|s| Path::new(s) == socket),
        "{} not in {servers:?}",
        socket.display()
    );
}

#[tokio::test]
#[ignore = "needs nvim"]
async fn finds_a_terminal_neovim_on_its_default_socket() {
    let script = if cfg!(target_os = "macos") {
        format!("script -q /dev/null {NVIM}")
    } else {
        format!("script -qc '{NVIM}' /dev/null")
    };
    let pane = Pane::run("terminal", &script);
    assert_in_serverlist(&pane.wait_for_socket().await);
}

#[tokio::test]
#[ignore = "needs nvim"]
async fn finds_a_neovim_started_through_a_symlink() {
    // Headless, because a terminal Neovim starts its server as `nvim` anyway.
    let command = r#"ln -s "$(command -v nvim)" vim
        ./vim -u NONE -i NONE -n --headless --listen "$PWD/v.sock""#;
    let pane = Pane::run("symlink", command);
    assert_eq!(pane.wait_for_socket().await, pane.dir.join("v.sock"));
}

#[tokio::test]
#[ignore = "needs nvim and bash"]
async fn finds_a_wrapped_neovim_that_keeps_its_first_argument() {
    let command = r#"cp -L "$(command -v nvim)" .nvim-wrapped
        bash -c 'exec -a nvim ./.nvim-wrapped -u NONE -i NONE -n --headless --listen "$PWD/w.sock"'"#;
    let pane = Pane::run("wrapped", command);
    assert_eq!(pane.wait_for_socket().await, pane.dir.join("w.sock"));
}

#[tokio::test]
#[ignore = "needs nvim"]
async fn finds_an_absolute_listen_path() {
    let pane = Pane::run(
        "absolute",
        &format!(r#"{HEADLESS} --listen "$PWD/my nvim.sock""#),
    );
    let found = pane.wait_for_socket().await;
    assert_eq!(found, pane.dir.join("my nvim.sock"));
    assert_in_serverlist(&found);
}

#[tokio::test]
#[ignore = "needs nvim"]
async fn finds_a_relative_listen_path_until_neovim_changes_directory() {
    let pane = Pane::run("relative", &format!("{HEADLESS} --listen ./foo.sock"));
    let found = pane.wait_for_socket().await;
    assert_eq!(found, pane.dir.join("foo.sock"));
    assert_in_serverlist(&found);

    // Nothing reports the directory the path was relative to, so it is lost.
    remote_expr(&found, "execute('cd /')");
    assert_eq!(pane.find().await, None);
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "needs nvim and unprivileged user namespaces"]
async fn finds_a_neovim_in_its_own_network_namespace() {
    let command = format!(r#"unshare -rn {HEADLESS} --listen "$PWD/ns.sock""#);
    let pane = Pane::run("netns", &command);
    let found = pane.wait_for_socket().await;
    assert_eq!(found, pane.dir.join("ns.sock"));
    assert_in_serverlist(&found);
}

#[tokio::test]
#[ignore = "needs nvim"]
async fn finds_the_same_default_socket_with_a_client_attached() {
    let pane = Pane::run("client", HEADLESS);
    let found = pane.wait_for_socket().await;
    assert_in_serverlist(&found);

    let _client = UnixStream::connect(&found).unwrap();
    assert_eq!(pane.find().await, Some(found));
}
