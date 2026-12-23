//! Checks this system's finder against sockets this test process holds.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::{
    env, fs,
    os::unix::net::{UnixListener, UnixStream},
    process::{self, Command},
};

use herdr_parrot::nvim::{SocketFinder, default_finder};

// One test for all sockets: it changes the working directory and the finder
// reports every socket of the process, both shared by the whole binary.
#[test]
fn a_listener_with_a_client_yields_one_absolute_path() -> anyhow::Result<()> {
    let dir = env::temp_dir().join(format!("parrot-finder-{}", process::id()));
    fs::create_dir_all(&dir)?;
    env::set_current_dir(&dir)?;
    let cwd = env::current_dir()?;

    for (bound, expected) in [
        (dir.join("with space.sock"), dir.join("with space.sock")),
        ("./relative.sock".into(), cwd.join("relative.sock")),
    ] {
        let listener = UnixListener::bind(&bound)?;
        let _client = UnixStream::connect(&bound)?;
        let _accepted = listener.accept()?;
        assert_eq!(
            default_finder().listening_sockets(process::id())?,
            [expected]
        );
    }
    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_spawned_child_is_reported() -> anyhow::Result<()> {
    let mut child = Command::new("sleep").arg("30").spawn()?;
    let found = default_finder().child_pids(process::id());
    let grandchildren = default_finder().child_pids(child.id());
    child.kill()?;
    child.wait()?;
    assert!(found?.contains(&child.id()));
    assert!(grandchildren?.is_empty());
    Ok(())
}

#[test]
fn a_missing_process_has_no_children_and_no_sockets() -> anyhow::Result<()> {
    // Above the PID limit of both systems, so never assigned.
    let pid = 9_999_999;
    assert!(default_finder().child_pids(pid)?.is_empty());
    assert!(default_finder().listening_sockets(pid)?.is_empty());
    Ok(())
}
