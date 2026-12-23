//! Process queries on Linux, through `/proc`.

use std::{collections::HashSet, ffi::OsStr, os::unix::ffi::OsStrExt, path::PathBuf};

#[cfg(target_os = "linux")]
pub use finder::LinuxSocketFinder;

/// The part that reads `/proc`; the parsers below build and are tested on any
/// Unix.
#[cfg(target_os = "linux")]
mod finder {
    use std::{collections::HashSet, fs, io, path::PathBuf};

    use super::{listening_paths, parent_pid, socket_inode};
    use crate::nvim::{DiscoveryError, SocketFinder, absolute_unique, empty_if_unreadable};

    /// Reads `/proc`.
    #[derive(Debug, Clone, Copy)]
    pub struct LinuxSocketFinder;

    impl SocketFinder for LinuxSocketFinder {
        fn child_pids(&self, pid: u32) -> Result<Vec<u32>, DiscoveryError> {
            let children = match children_from_tasks(pid) {
                // The `children` files need a kernel option that some kernels
                // lack. A thread or process that just exited also ends up
                // here, for which the scan is right too.
                Err(e) if e.kind() == io::ErrorKind::NotFound => children_from_scan(pid),
                other => other,
            };
            Ok(empty_if_unreadable(children)?)
        }

        fn listening_sockets(&self, pid: u32) -> Result<Vec<PathBuf>, DiscoveryError> {
            let inodes = empty_if_unreadable(socket_inodes(pid))?;
            if inodes.is_empty() {
                return Ok(Vec::new());
            }
            // The process's own table: `/proc/net/unix` lists only the sockets of
            // this process's network namespace, and Neovim may be in another.
            let table = empty_if_unreadable(fs::read(format!("/proc/{pid}/net/unix")))?;
            let paths = listening_paths(&table, &inodes);
            if paths.is_empty() {
                return Ok(paths);
            }
            let cwd = fs::read_link(format!("/proc/{pid}/cwd")).ok();
            Ok(absolute_unique(paths, cwd.as_deref()))
        }
    }

    fn children_from_tasks(pid: u32) -> io::Result<Vec<u32>> {
        let mut children = Vec::new();
        for task in fs::read_dir(format!("/proc/{pid}/task"))? {
            let list = fs::read_to_string(task?.path().join("children"))?;
            children.extend(
                list.split_whitespace()
                    .filter_map(|pid| pid.parse::<u32>().ok()),
            );
        }
        Ok(children)
    }

    pub(super) fn children_from_scan(parent: u32) -> io::Result<Vec<u32>> {
        let mut children = Vec::new();
        for entry in fs::read_dir("/proc")? {
            let entry = entry?;
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse().ok())
            else {
                continue;
            };
            // Processes exit during the scan; one that is gone is no child.
            let Ok(stat) = fs::read(entry.path().join("stat")) else {
                continue;
            };
            if parent_pid(&stat) == Some(parent) {
                children.push(pid);
            }
        }
        Ok(children)
    }

    fn socket_inodes(pid: u32) -> io::Result<HashSet<u64>> {
        let mut inodes = HashSet::new();
        for fd in fs::read_dir(format!("/proc/{pid}/fd"))? {
            // A descriptor may be closed between listing and reading it.
            if let Ok(link) = fs::read_link(fd?.path()) {
                inodes.extend(link.to_str().and_then(socket_inode));
            }
        }
        Ok(inodes)
    }
}

/// Paths of the listening sockets in the text of `/proc/<pid>/net/unix` whose inode
/// is in `inodes`, as they were bound. Abstract sockets are left out.
fn listening_paths(table: &[u8], inodes: &HashSet<u64>) -> Vec<PathBuf> {
    table
        .split(|&b| b == b'\n')
        .filter_map(|line| {
            let (inode, path) = listening_row(line)?;
            inodes
                .contains(&inode)
                .then(|| PathBuf::from(OsStr::from_bytes(path)))
        })
        .collect()
}

/// Inode and path of a row for a listening socket with a file system path.
fn listening_row(line: &[u8]) -> Option<(u64, &[u8])> {
    /// `__SO_ACCEPTCON`: the socket is listening.
    const ACCEPTS_CONNECTIONS: u32 = 0x0001_0000;
    /// `SS_UNCONNECTED`: what a listening socket reports as its state.
    const UNCONNECTED: u8 = 1;

    // Num RefCount Protocol Flags Type St Inode Path
    let mut rest = line;
    let mut fields = [""; 7];
    for field in &mut fields {
        // The inode is padded with spaces on the left.
        rest = rest.trim_ascii_start();
        let end = rest.iter().position(|&b| b == b' ').unwrap_or(rest.len());
        let (value, tail) = rest.split_at(end);
        *field = str::from_utf8(value).ok()?;
        rest = tail;
    }
    let [_, _, _, flags, _, state, inode] = fields;
    // Everything after the one separating space is the path, spaces included.
    let path = rest.strip_prefix(b" ")?;

    let listening = u32::from_str_radix(flags, 16).ok()? & ACCEPTS_CONNECTIONS != 0
        && u8::from_str_radix(state, 16).ok()? == UNCONNECTED;
    let on_file_system = !path.is_empty() && !path.starts_with(b"@");
    (listening && on_file_system).then_some((inode.parse().ok()?, path))
}

/// The parent PID in the text of a `/proc/<pid>/stat`.
fn parent_pid(stat: &[u8]) -> Option<u32> {
    // The command name is in parentheses and may itself contain spaces and
    // parentheses, so the fields are counted from the last one.
    let name_end = stat.iter().rposition(|&b| b == b')')?;
    let fields = str::from_utf8(&stat[name_end + 1..]).ok()?;
    fields.split_ascii_whitespace().nth(1)?.parse().ok()
}

/// The inode in a `/proc/<pid>/fd` link to a socket: `socket:[<inode>]`.
fn socket_inode(link: &str) -> Option<u64> {
    link.strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &[u8] = include_bytes!("../../tests/fixtures/proc_net_unix.txt");

    fn paths(inodes: &[u64]) -> Vec<PathBuf> {
        listening_paths(TABLE, &inodes.iter().copied().collect())
    }

    #[test]
    fn listeners_are_kept_and_accepted_connections_dropped() {
        // The listener and the two connections accepted from it.
        assert_eq!(
            paths(&[41001, 41002, 41003]),
            [PathBuf::from("/run/user/1000/nvim.900.0")]
        );
    }

    #[test]
    fn only_the_given_inodes_are_reported() {
        assert_eq!(paths(&[7]), [PathBuf::from("/run/short-inode.sock")]);
        assert!(paths(&[]).is_empty());
    }

    #[test]
    fn abstract_and_unnamed_sockets_are_dropped() {
        assert!(paths(&[41004, 41005]).is_empty());
    }

    #[test]
    fn a_path_with_spaces_is_kept_whole() {
        assert_eq!(
            paths(&[41006]),
            [PathBuf::from("/tmp/my  project/nvim 1.sock")]
        );
    }

    #[test]
    fn a_relative_path_is_reported_as_bound_and_an_unlinked_one_still_listed() {
        assert_eq!(paths(&[41007]), [PathBuf::from("./foo.sock")]);
        assert_eq!(paths(&[41008]), [PathBuf::from("/tmp/unlinked.sock")]);
    }

    #[test]
    fn parent_pid_is_read_after_the_command_name() {
        assert_eq!(parent_pid(b"900 (nvim) S 812 900 812 34816"), Some(812));
        assert_eq!(parent_pid(b"900 (a) R 1 (b) S 812 900 812"), Some(812));
        assert_eq!(parent_pid(b"garbage"), None);
    }

    #[test]
    fn only_socket_links_have_an_inode() {
        assert_eq!(socket_inode("socket:[41001]"), Some(41001));
        assert_eq!(socket_inode("pipe:[41001]"), None);
        assert_eq!(socket_inode("/dev/null"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_scan_used_without_children_files_finds_a_child() -> std::io::Result<()> {
        let mut child = std::process::Command::new("sleep").arg("30").spawn()?;
        let found = finder::children_from_scan(std::process::id());
        child.kill()?;
        child.wait()?;
        assert!(found?.contains(&child.id()));
        Ok(())
    }
}
