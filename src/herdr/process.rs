//! What runs in a pane, as `pane.process_info` reports it.

use serde::Deserialize;

/// The processes in the foreground of one pane.
#[derive(Debug, Clone, Deserialize)]
pub struct ProcessInfo {
    shell_pid: Option<u32>,
    foreground_process_group_id: Option<u32>,
    #[serde(default)]
    foreground_processes: Vec<Process>,
}

#[derive(Debug, Clone, Deserialize)]
struct Process {
    pid: u32,
    cmdline: Option<String>,
}

impl ProcessInfo {
    /// The command line running in the pane, or `None` at an idle prompt, where
    /// the only process in the foreground is the shell itself.
    #[must_use]
    pub fn command(&self) -> Option<&str> {
        let running = || {
            self.foreground_processes
                .iter()
                .filter(|p| Some(p.pid) != self.shell_pid)
        };
        // A pipeline or a script has several processes; the group's leader is
        // the one the user typed first.
        running()
            .find(|p| Some(p.pid) == self.foreground_process_group_id)
            .or_else(|| running().next())
            .and_then(|p| p.cmdline.as_deref())
            .filter(|cmdline| !cmdline.trim().is_empty())
    }
}
