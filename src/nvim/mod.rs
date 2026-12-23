//! Finds the RPC socket of the Neovim running under a process.
//!
//! The operating system is asked which Unix sockets Neovim listens on, so any
//! `--listen` path is found and Neovim needs no configuration.

use std::{
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::collections::HashSet;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tokio::{
    task::spawn_blocking,
    time::{Instant, timeout_at},
};
use tracing::debug;

#[cfg(any(target_os = "linux", all(test, unix)))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(test, not(any(target_os = "macos", target_os = "linux"))))]
mod other;
mod tree;
mod validate;

#[cfg(target_os = "linux")]
pub use linux::LinuxSocketFinder;
#[cfg(target_os = "macos")]
pub use macos::MacSocketFinder;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub use other::UnsupportedFinder;

/// What the operating system can tell about a process.
///
/// A process that has exited or may not be inspected has no children and no
/// sockets; it is not an error.
pub trait SocketFinder: Send + Sync + 'static {
    /// PIDs whose parent is `pid`.
    ///
    /// # Errors
    ///
    /// Fails if the operating system query fails, or is not supported.
    fn child_pids(&self, pid: u32) -> Result<Vec<u32>, DiscoveryError>;

    /// Absolute paths of the Unix sockets `pid` is listening on, without
    /// duplicates. Abstract sockets are left out.
    ///
    /// # Errors
    ///
    /// Fails if the operating system query fails, or is not supported.
    fn listening_sockets(&self, pid: u32) -> Result<Vec<PathBuf>, DiscoveryError>;
}

/// Why discovery could not run. Finding no Neovim is not an error.
#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
    /// An operating system query failed for a reason other than permission.
    #[error("process query failed: {0}")]
    Os(String),
    /// Reading process information failed.
    #[error("reading process information failed: {0}")]
    Io(#[from] io::Error),
    /// The background task that walks the processes panicked.
    #[error("the process walk panicked")]
    Panicked,
    /// There is no finder for this operating system.
    #[error("finding Neovim sockets is not supported on this operating system")]
    Unsupported,
}

/// The finder for the operating system this was built for.
#[must_use]
pub fn default_finder() -> impl SocketFinder {
    #[cfg(target_os = "macos")]
    return MacSocketFinder;
    #[cfg(target_os = "linux")]
    return LinuxSocketFinder;
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    return UnsupportedFinder;
}

/// The RPC socket of the Neovim running under `shell_pid`, or `None` if there
/// is none. With several, the one closest to `shell_pid` wins.
///
/// Answers within `budget`. If it runs out, the result is the best socket
/// confirmed so far.
///
/// # Errors
///
/// Fails if the processes under `shell_pid` cannot be examined.
pub async fn find_nvim_socket(
    shell_pid: u32,
    finder: Arc<impl SocketFinder>,
    budget: Duration,
) -> Result<Option<PathBuf>, DiscoveryError> {
    let deadline = Instant::now() + budget;
    let walk = spawn_blocking(move || candidate_sockets(shell_pid, &*finder));
    // A blocking thread cannot be cancelled: past the deadline it finishes in
    // the background and its result is dropped.
    let Ok(walked) = timeout_at(deadline, walk).await else {
        return Ok(None);
    };
    let paths = walked.map_err(|_| DiscoveryError::Panicked)??;
    Ok(validate::first_valid(paths, deadline).await)
}

/// Sockets of the Neovims under `shell_pid`, most preferred first.
fn candidate_sockets(
    shell_pid: u32,
    finder: &impl SocketFinder,
) -> Result<Vec<PathBuf>, DiscoveryError> {
    let descendants = tree::descendants(shell_pid, |pid| finder.child_pids(pid))?;
    let pids: Vec<Pid> = descendants
        .iter()
        .map(|&(pid, _)| Pid::from_u32(pid))
        .collect();

    let mut system = System::new().map_err(|e| DiscoveryError::Os(e.to_string()))?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&pids),
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always)
            .with_cwd(UpdateKind::Always),
    );
    let processes: Vec<tree::Process> = descendants
        .into_iter()
        .filter_map(|(pid, depth)| {
            let process = system.process(Pid::from_u32(pid))?;
            Some(tree::Process {
                pid,
                depth,
                is_nvim: is_nvim(
                    process.cmd().first().map(OsString::as_os_str),
                    process.exe(),
                    process.cwd(),
                ),
                is_embedded: process.cmd().iter().any(|arg| arg == "--embed"),
            })
        })
        .collect();

    sockets_of(&tree::candidates(&processes), finder)
}

/// Sockets of all `candidates`, in order. One that cannot be queried is
/// skipped, since another may still have the socket; it is an error only if
/// every query fails.
fn sockets_of(
    candidates: &[u32],
    finder: &impl SocketFinder,
) -> Result<Vec<PathBuf>, DiscoveryError> {
    let mut sockets = Vec::new();
    let mut any_answered = false;
    let mut first_error = None;
    for &pid in candidates {
        match finder.listening_sockets(pid) {
            Ok(found) => {
                any_answered = true;
                sockets.extend(found);
            }
            Err(error) => {
                debug!(pid, %error, "skipping a Neovim whose sockets cannot be read");
                first_error.get_or_insert(error);
            }
        }
    }
    match first_error {
        Some(error) if !any_answered => Err(error),
        _ => Ok(sockets),
    }
}

/// Whether a process started as `argv0` from the executable `exe`, and working
/// in `cwd`, is Neovim.
///
/// The process name is not enough: a symlink such as `vim` or a wrapper's
/// binary such as `.nvim-wrapped` gives it another one. A wrong match does no
/// harm, since its sockets still have to be confirmed by Neovim itself.
fn is_nvim(argv0: Option<&OsStr>, exe: Option<&Path>, cwd: Option<&Path>) -> bool {
    let named_nvim = |path: &Path| path.file_name() == Some(OsStr::new("nvim"));
    if argv0.is_some_and(|argv0| named_nvim(Path::new(argv0))) {
        return true;
    }
    let Some(exe) = exe else {
        return false;
    };
    // macOS reports the path that was run: possibly a symlink, and relative if
    // it was typed that way. A relative one means nothing in this process's
    // own directory, so without `cwd` only its name is looked at.
    let path = cwd.map_or_else(|| exe.to_path_buf(), |cwd| cwd.join(exe));
    let resolved = path
        .is_absolute()
        .then(|| path.canonicalize().ok())
        .flatten();
    named_nvim(resolved.as_deref().unwrap_or(exe))
}

/// Replaces the error for a process that exited or may not be inspected with
/// an empty result.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn empty_if_unreadable<T: Default>(result: io::Result<T>) -> io::Result<T> {
    // "No such process" on both systems; it has no `ErrorKind` of its own.
    const ESRCH: i32 = 3;
    match result {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            ) || e.raw_os_error() == Some(ESRCH) =>
        {
            Ok(T::default())
        }
        other => other,
    }
}

/// Makes `paths` absolute against `cwd` and drops duplicates, keeping order.
///
/// Relative paths are dropped if `cwd` is unknown or not absolute itself: left
/// relative, they would later be looked up in this process's own directory and
/// could match a socket that belongs to another Neovim.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn absolute_unique(paths: Vec<PathBuf>, cwd: Option<&Path>) -> Vec<PathBuf> {
    let cwd = cwd.unwrap_or(Path::new(""));
    let mut seen = HashSet::new();
    paths
        .into_iter()
        // Collecting the components drops the `.` of a path like `./a.sock`.
        .map(|path| cwd.join(path).components().collect::<PathBuf>())
        .filter(|path| path.is_absolute() && seen.insert(path.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn relative_paths_are_resolved_and_duplicates_removed() {
        let paths = [
            "/run/a.sock",
            "./b.sock",
            "sub/c.sock",
            "/run/a.sock",
            "/work/b.sock",
        ];
        assert_eq!(
            absolute_unique(paths.map(PathBuf::from).to_vec(), Some(Path::new("/work"))),
            ["/run/a.sock", "/work/b.sock", "/work/sub/c.sock"].map(PathBuf::from)
        );
    }

    // Left relative, a path would be looked up in this process's own working
    // directory, where another Neovim may be listening.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn relative_paths_are_dropped_when_the_working_directory_is_unreadable() {
        let paths = || ["./foo.sock", "/run/a.sock"].map(PathBuf::from).to_vec();
        let absolute = [PathBuf::from("/run/a.sock")];
        assert_eq!(absolute_unique(paths(), None), absolute);
        // Linux reports a directory outside this process's root like this.
        let unreachable = Path::new("(unreachable)/work");
        assert_eq!(absolute_unique(paths(), Some(unreachable)), absolute);
    }

    /// Fails for odd PIDs, has a socket for 2, and none for other even ones.
    struct PartlyFailingFinder;
    impl SocketFinder for PartlyFailingFinder {
        fn child_pids(&self, _: u32) -> Result<Vec<u32>, DiscoveryError> {
            Ok(Vec::new())
        }
        fn listening_sockets(&self, pid: u32) -> Result<Vec<PathBuf>, DiscoveryError> {
            match pid {
                2 => Ok(vec![PathBuf::from("/run/2.sock")]),
                pid if pid % 2 == 0 => Ok(Vec::new()),
                pid => Err(DiscoveryError::Os(format!("failed for {pid}"))),
            }
        }
    }

    #[test]
    fn a_failing_candidate_does_not_hide_the_others() {
        let found = sockets_of(&[1, 2, 3], &PartlyFailingFinder);
        assert_eq!(found.unwrap(), [PathBuf::from("/run/2.sock")]);
        assert!(
            sockets_of(&[1, 4], &PartlyFailingFinder)
                .unwrap()
                .is_empty()
        );
        assert!(sockets_of(&[], &PartlyFailingFinder).unwrap().is_empty());
    }

    #[test]
    fn it_is_an_error_when_every_candidate_fails() {
        let found = sockets_of(&[1, 3], &PartlyFailingFinder);
        assert!(
            matches!(&found, Err(DiscoveryError::Os(e)) if e == "failed for 1"),
            "{found:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn neovim_is_recognized_by_its_first_argument_or_resolved_executable() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("parrot-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let (real, link) = (dir.join("nvim"), dir.join("vim"));
        std::fs::write(&real, "")?;
        std::os::unix::fs::symlink(&real, &link)?;
        let nvim = |argv0: &str, exe: &Path| is_nvim(Some(OsStr::new(argv0)), Some(exe), None);

        let plain = nvim("nvim", &real);
        let symlinked = nvim("vim", &link);
        let relative = |cwd| is_nvim(Some(OsStr::new("./vim")), Some(Path::new("./vim")), cwd);
        let relative_in_its_cwd = relative(Some(&dir));
        let relative_without_cwd = relative(None);
        std::fs::remove_dir_all(&dir)?;
        assert!(plain);
        assert!(symlinked);
        assert!(relative_in_its_cwd);
        assert!(!relative_without_cwd);

        // A wrapper that keeps the name it was called by.
        let wrapped = Path::new("/nix/bin/.nvim-wrapped");
        assert!(nvim("/usr/bin/nvim", wrapped));
        // The binary was replaced while running, so it cannot be resolved.
        assert!(nvim("vim", Path::new("/gone/nvim")));
        assert!(is_nvim(Some(OsStr::new("nvim")), None, None));

        assert!(!nvim(".nvim-wrapped", wrapped));
        assert!(!nvim("nvim-qt", Path::new("/gone/nvim-qt")));
        assert!(!is_nvim(None, None, None));
        Ok(())
    }

    struct SlowFinder;
    impl SocketFinder for SlowFinder {
        fn child_pids(&self, _: u32) -> Result<Vec<u32>, DiscoveryError> {
            thread::sleep(Duration::from_millis(800));
            Ok(Vec::new())
        }
        fn listening_sockets(&self, _: u32) -> Result<Vec<PathBuf>, DiscoveryError> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn a_slow_walk_does_not_exceed_the_budget() {
        let start = Instant::now();
        let found = find_nvim_socket(1, Arc::new(SlowFinder), Duration::from_millis(50)).await;
        assert!(matches!(found, Ok(None)), "{found:?}");
        assert!(start.elapsed() < Duration::from_millis(500));
    }

    struct PanickingFinder;
    impl SocketFinder for PanickingFinder {
        fn child_pids(&self, _: u32) -> Result<Vec<u32>, DiscoveryError> {
            panic!("expected by the test")
        }
        fn listening_sockets(&self, _: u32) -> Result<Vec<PathBuf>, DiscoveryError> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn a_panicking_walk_is_an_error() {
        let found = find_nvim_socket(1, Arc::new(PanickingFinder), Duration::from_secs(5)).await;
        assert!(matches!(found, Err(DiscoveryError::Panicked)), "{found:?}");
    }

    #[tokio::test]
    async fn an_unsupported_system_is_a_clear_error() {
        let finder = Arc::new(other::UnsupportedFinder);
        let found = find_nvim_socket(1, finder, Duration::from_secs(5)).await;
        assert!(
            matches!(found, Err(DiscoveryError::Unsupported)),
            "{found:?}"
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn no_neovim_under_the_pid_is_none() -> io::Result<()> {
        // `sh` stays alive as the parent because of the trailing command.
        let mut shell = std::process::Command::new("sh")
            .args(["-c", "sleep 2; :"])
            .spawn()?;
        let finder = Arc::new(default_finder());
        let found = find_nvim_socket(shell.id(), finder, Duration::from_secs(5)).await;
        shell.kill()?;
        shell.wait()?;
        assert!(matches!(found, Ok(None)), "{found:?}");
        Ok(())
    }
}
