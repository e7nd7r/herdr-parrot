//! Confirms that a socket is a Neovim RPC server.

use std::{
    future::Future,
    path::{Path, PathBuf},
};

use nvim_rs::{Value, create::tokio::new_path, rpc::handler::Dummy};
use tokio::{
    fs::canonicalize,
    task::{JoinHandle, JoinSet},
    time::{Instant, timeout_at},
};

/// All servers of the Neovim, as absolute paths. Neovim expands them because
/// `serverlist()` returns a relative path as it was given, and only Neovim
/// knows the directory it belongs to. (`v:servername` has just the first.)
const SERVERS: &str = r#"map(serverlist(), 'fnamemodify(v:val, ":p")')"#;

/// The first of `paths` that Neovim confirms as its own server. At `deadline`,
/// the first one confirmed by then.
pub(super) async fn first_valid(paths: Vec<PathBuf>, deadline: Instant) -> Option<PathBuf> {
    let checks = paths
        .iter()
        .cloned()
        .map(|path| async move { is_own_server(&path).await });
    let accepted = first_accepted(checks, deadline).await?;
    paths.into_iter().nth(accepted)
}

/// Runs `checks` concurrently and returns the index of the first that accepts,
/// once every earlier one has answered or `deadline` has passed.
async fn first_accepted<F>(checks: impl Iterator<Item = F>, deadline: Instant) -> Option<usize>
where
    F: Future<Output = bool> + Send + 'static,
{
    // Dropping the set on return cancels the checks still running.
    let mut running = JoinSet::new();
    let mut verdicts = Vec::new();
    // A check that panics returns nothing, so its task ID identifies it.
    let mut task_ids = Vec::new();
    for check in checks {
        verdicts.push(None);
        task_ids.push(running.spawn(check).id());
    }
    while let Ok(Some(finished)) = timeout_at(deadline, running.join_next_with_id()).await {
        let (id, accepted) = finished.unwrap_or_else(|error| (error.id(), false));
        if let Some(index) = task_ids.iter().position(|task_id| *task_id == id) {
            verdicts[index] = Some(accepted);
        }
        let undecided = verdicts.iter().position(|verdict| *verdict != Some(false));
        if let Some(index) = undecided
            && verdicts[index] == Some(true)
        {
            return Some(index);
        }
    }
    verdicts.iter().position(|verdict| *verdict == Some(true))
}

/// Whether a Neovim answers on `path` and lists it among its servers. A plugin
/// may listen on a socket of its own, which this rejects.
async fn is_own_server(path: &Path) -> bool {
    let Ok((nvim, io)) = new_path(path, Dummy::new()).await else {
        return false;
    };
    let _io = AbortOnDrop(io);
    let Ok(Value::Array(servers)) = nvim.eval(SERVERS).await else {
        return false;
    };
    let Ok(wanted) = canonicalize(path).await else {
        return false;
    };
    for server in servers.iter().filter_map(Value::as_str) {
        if canonicalize(server)
            .await
            .is_ok_and(|server| server == wanted)
        {
            return true;
        }
    }
    false
}

/// Stops the task that reads the connection, which would otherwise keep it
/// open for as long as Neovim runs.
struct AbortOnDrop<T>(JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::{
        fs,
        io::{Read, Write},
        os::unix::net::UnixListener,
        path::Path,
        process, thread,
        time::Duration,
    };

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("parrot-{name}-{}", process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Accepts one client and answers its first request with `servers`, after
    /// `delay`.
    fn serve(path: &Path, servers: &[&Path], delay: Duration) {
        let listener = UnixListener::bind(path).unwrap();
        // MessagePack: response, request id 0, no error, array of strings.
        let mut reply = vec![
            0x94,
            1,
            0,
            0xc0,
            0x90 | u8::try_from(servers.len()).unwrap(),
        ];
        for server in servers {
            let server = server.to_str().unwrap().as_bytes();
            reply.extend([0xd9, u8::try_from(server.len()).unwrap()]);
            reply.extend(server);
        }
        thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            let _ = client.read(&mut [0; 1024]);
            thread::sleep(delay);
            let _ = client.write_all(&reply);
            // Holds the connection open until the client closes it.
            let _ = client.read(&mut [0; 1024]);
        });
    }

    fn within(budget: Duration) -> Instant {
        Instant::now() + budget
    }

    #[tokio::test]
    async fn a_socket_in_the_server_list_is_accepted_even_if_not_first() {
        let dir = TempDir::new("listed");
        let (first, second) = (dir.0.join("first"), dir.0.join("second"));
        fs::write(&first, "").unwrap();
        serve(&second, &[&first, &second], Duration::ZERO);
        let found = first_valid(vec![second.clone()], within(Duration::from_secs(5))).await;
        assert_eq!(found, Some(second));
    }

    #[tokio::test]
    async fn plugin_stale_and_missing_sockets_are_rejected() {
        let dir = TempDir::new("rejected");
        let (plugin, stale) = (dir.0.join("plugin"), dir.0.join("stale"));
        serve(&plugin, &[&dir.0.join("nvim")], Duration::ZERO);
        // Dropping the listener leaves its file behind.
        drop(UnixListener::bind(&stale).unwrap());
        let paths = vec![plugin, stale, dir.0.join("missing")];
        assert_eq!(
            first_valid(paths, within(Duration::from_secs(5))).await,
            None
        );
    }

    #[tokio::test]
    async fn a_slower_socket_with_priority_still_wins() {
        let dir = TempDir::new("order");
        let (slow, fast) = (dir.0.join("slow"), dir.0.join("fast"));
        serve(&slow, &[&slow], Duration::from_millis(100));
        serve(&fast, &[&fast], Duration::ZERO);
        let found = first_valid(vec![slow.clone(), fast], within(Duration::from_secs(5))).await;
        assert_eq!(found, Some(slow));
    }

    #[tokio::test]
    async fn on_timeout_the_accepted_lower_priority_socket_is_returned() {
        let dir = TempDir::new("timeout");
        let (silent, good) = (dir.0.join("silent"), dir.0.join("good"));
        let _never_accepts = UnixListener::bind(&silent).unwrap();
        serve(&good, &[&good], Duration::ZERO);
        let start = Instant::now();
        let found = first_valid(
            vec![silent, good.clone()],
            within(Duration::from_millis(400)),
        );
        assert_eq!(found.await, Some(good));
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn a_panicking_check_counts_as_a_rejection() {
        let checks = (0..3).map(|index| async move {
            match index {
                0 => panic!("expected by the test"),
                1 => true,
                _ => std::future::pending().await,
            }
        });
        let start = Instant::now();
        let accepted = first_accepted(checks, within(Duration::from_secs(2))).await;
        assert_eq!(accepted, Some(1));
        // Settled without waiting for the check that never finishes.
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn a_socket_that_never_answers_does_not_exceed_the_deadline() {
        let dir = TempDir::new("silent");
        let silent = dir.0.join("silent");
        let _never_accepts = UnixListener::bind(&silent).unwrap();
        let start = Instant::now();
        assert_eq!(
            first_valid(vec![silent], within(Duration::from_millis(100))).await,
            None
        );
        assert!(start.elapsed() < Duration::from_millis(700));
    }
}
