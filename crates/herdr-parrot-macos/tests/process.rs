//! Checks the wrappers against this test process, whose state is known.
#![cfg(target_os = "macos")]

use std::{
    fs, io,
    os::unix::net::{UnixListener, UnixStream},
    process::{self, Command},
};

use herdr_parrot_macos::{child_pids, cwd, listening_unix_sockets};

// The only test here that binds a socket: the wrapper reports the sockets of
// the whole process, and tests in one binary share it.
#[test]
fn listener_with_a_connected_client_yields_exactly_one_path() -> io::Result<()> {
    let dir = std::env::temp_dir().join(format!("parrot-macos-{}", process::id()));
    fs::create_dir_all(&dir)?;
    let path = dir.join("with space.sock");

    let listener = UnixListener::bind(&path)?;
    let _client = UnixStream::connect(&path)?;
    // The accepted socket reports the listener's path too, so it must be
    // filtered out by its state.
    let _accepted = listener.accept()?;
    let found = listening_unix_sockets(process::id());

    fs::remove_dir_all(&dir)?;
    assert_eq!(found?, [path]);
    Ok(())
}

#[test]
fn cwd_is_the_process_working_directory() -> io::Result<()> {
    assert_eq!(cwd(process::id())?, std::env::current_dir()?);
    Ok(())
}

#[test]
fn child_pids_includes_a_spawned_child() -> io::Result<()> {
    let mut child = Command::new("sleep").arg("30").spawn()?;
    let found = child_pids(process::id());
    child.kill()?;
    child.wait()?;
    assert!(found?.contains(&child.id()));
    Ok(())
}

#[test]
fn a_process_that_does_not_exist_is_an_error_not_a_panic() {
    // Above the kernel's PID limit, so never assigned.
    let pid = 9_999_999;
    assert!(cwd(pid).is_err());
    assert!(listening_unix_sockets(pid).is_err());
    // Does not fit the kernel's signed PID type.
    assert!(cwd(u32::MAX).is_err());
}

#[test]
fn a_process_without_children_yields_none_despite_an_earlier_os_error() -> io::Result<()> {
    let mut child = Command::new("sleep").arg("30").spawn()?;
    // Leaves errno set on this thread.
    assert!(fs::File::open("/nonexistent").is_err());
    let found = child_pids(child.id());
    child.kill()?;
    child.wait()?;
    assert_eq!(found?, []);
    Ok(())
}
