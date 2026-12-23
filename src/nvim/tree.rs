//! Which processes under a shell may be the Neovim server, and in what order.

use std::collections::{HashSet, VecDeque};

/// A process under the shell.
#[derive(Debug, Clone, Copy)]
pub(super) struct Process {
    pub pid: u32,
    /// Generations below the shell; its children are at 1.
    pub depth: usize,
    pub is_nvim: bool,
    /// Started with `--embed`.
    pub is_embedded: bool,
}

/// Every process below `root` with its depth, shallowest first.
pub(super) fn descendants<E>(
    root: u32,
    child_pids: impl Fn(u32) -> Result<Vec<u32>, E>,
) -> Result<Vec<(u32, usize)>, E> {
    let mut found = Vec::new();
    // Processes come and go during the walk, so a reused PID could make it
    // loop; each PID is visited once.
    let mut seen = HashSet::from([root]);
    let mut queue = VecDeque::from([(root, 0)]);
    while let Some((parent, depth)) = queue.pop_front() {
        for pid in child_pids(parent)? {
            if seen.insert(pid) {
                found.push((pid, depth + 1));
                queue.push_back((pid, depth + 1));
            }
        }
    }
    Ok(found)
}

/// PIDs that may own the RPC socket, most preferred first.
pub(super) fn candidates(processes: &[Process]) -> Vec<u32> {
    let mut nvims: Vec<&Process> = processes.iter().filter(|p| p.is_nvim).collect();
    // In a terminal, Neovim is a client plus an `--embed` child that owns the
    // socket. Without any such child, each Neovim is its own server.
    if nvims.iter().any(|p| p.is_embedded) {
        nvims.retain(|p| p.is_embedded);
    }
    nvims.sort_by_key(|p| p.depth);
    nvims.into_iter().map(|p| p.pid).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nvim(pid: u32, depth: usize, is_embedded: bool) -> Process {
        Process {
            pid,
            depth,
            is_nvim: true,
            is_embedded,
        }
    }

    #[test]
    fn descendants_are_listed_by_depth_without_the_root() {
        let found = descendants(1, |pid| {
            Ok::<_, ()>(match pid {
                1 => vec![10, 11],
                10 => vec![20],
                20 => vec![30],
                _ => vec![],
            })
        });
        assert_eq!(found, Ok(vec![(10, 1), (11, 1), (20, 2), (30, 3)]));
    }

    #[test]
    fn a_cycle_from_a_reused_pid_ends() {
        let found = descendants(1, |pid| Ok::<_, ()>(vec![if pid == 1 { 2 } else { 1 }]));
        assert_eq!(found, Ok(vec![(2, 1)]));
    }

    #[test]
    fn a_failed_query_is_reported() {
        assert_eq!(descendants(1, |_| Err("failed")), Err("failed"));
    }

    #[test]
    fn an_embedded_server_wins_over_its_terminal_client() {
        assert_eq!(candidates(&[nvim(10, 1, false), nvim(20, 2, true)]), [20]);
    }

    #[test]
    fn the_shallowest_server_comes_first() {
        assert_eq!(
            candidates(&[nvim(40, 5, true), nvim(20, 2, true)]),
            [20, 40]
        );
    }

    #[test]
    fn without_an_embedded_server_a_plain_neovim_is_used() {
        assert_eq!(
            candidates(&[nvim(20, 2, false), nvim(10, 1, false)]),
            [10, 20]
        );
    }

    #[test]
    fn other_programs_are_ignored_even_with_an_embed_argument() {
        let other = Process {
            pid: 5,
            depth: 1,
            is_nvim: false,
            is_embedded: true,
        };
        assert_eq!(candidates(&[other]), Vec::<u32>::new());
        assert_eq!(candidates(&[other, nvim(10, 1, false)]), [10]);
    }
}
