//! Safe functions over the macOS calls that describe another process.
//!
//! All `unsafe` code of the workspace lives here, so the main crate can forbid
//! it outright.
#![cfg(target_os = "macos")]
#![deny(unsafe_op_in_unsafe_fn)]

use std::{
    ffi::OsString,
    io,
    mem::{self, MaybeUninit},
    os::unix::ffi::OsStringExt,
    path::PathBuf,
};

use libc::c_char;
use libproc::{
    file_info::{ListFDs, ProcFDInfo, ProcFDType, pidfdinfo},
    net_info::{SocketFDInfo, SocketInfoKind},
    proc_pid::listpidinfo,
    processes::{ProcFilter, pids_by_type},
};

/// PIDs whose parent is `pid`. Empty when there are none, including when `pid`
/// does not exist.
///
/// # Errors
///
/// Returns the OS error if the process list cannot be read.
pub fn child_pids(pid: u32) -> io::Result<Vec<u32>> {
    // libproc reads "no matches" as a failure if errno is already set.
    clear_errno();
    pids_by_type(ProcFilter::ByParentProcess { ppid: pid })
}

/// Paths of the Unix sockets `pid` is listening on, exactly as they were passed
/// to `bind`: they may be relative to the process's working directory.
///
/// Sockets accepted from a client carry the listener's path as well; they are
/// left out because they are not in listen state.
///
/// # Errors
///
/// Returns the OS error if the process does not exist or may not be inspected.
pub fn listening_unix_sockets(pid: u32) -> io::Result<Vec<PathBuf>> {
    let pid = to_os_pid(pid)?;
    let mut paths = Vec::new();
    for fd in open_fds(pid)? {
        if !matches!(fd.proc_fdtype.into(), ProcFDType::Socket) {
            continue;
        }
        // The process keeps running, so a descriptor may be closed between
        // listing and reading it; that is not a failure of the query.
        let Ok(socket) = pidfdinfo::<SocketFDInfo>(pid, fd.proc_fd) else {
            continue;
        };
        if let Some(path) = listening_path(&socket) {
            paths.push(path);
        }
    }
    Ok(paths)
}

/// Working directory of `pid`.
///
/// # Errors
///
/// Returns the OS error if the process does not exist or may not be inspected.
pub fn cwd(pid: u32) -> io::Result<PathBuf> {
    let pid = to_os_pid(pid)?;
    let mut info = MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
    let size = libc::c_int::try_from(mem::size_of_val(&info)).map_err(io::Error::other)?;
    // SAFETY: the buffer is valid for writes of `size` bytes, which is its
    // exact size, and the kernel writes no more than that.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written <= 0 {
        return Err(io::Error::last_os_error());
    }
    if written != size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    // SAFETY: the struct holds only integers and integer arrays, for which any
    // bit pattern is valid, and it was zeroed and then filled by the kernel.
    let info = unsafe { info.assume_init() };
    path_from_c_chars(info.pvi_cdir.vip_path.as_flattened())
        .ok_or_else(|| io::ErrorKind::NotFound.into())
}

fn to_os_pid(pid: u32) -> io::Result<i32> {
    i32::try_from(pid).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
}

fn clear_errno() {
    // SAFETY: `__error` returns a valid pointer to the calling thread's errno.
    unsafe { *libc::__error() = 0 };
}

fn open_fds(pid: i32) -> io::Result<Vec<ProcFDInfo>> {
    let mut capacity = 256;
    loop {
        // libproc reports failures as text; errno keeps the OS error code, and
        // clearing it first tells "no descriptors" from a real failure.
        clear_errno();
        match listpidinfo::<ListFDs>(pid, capacity) {
            // A full buffer means the kernel may have had more to report.
            Ok(fds) if fds.len() >= capacity => capacity *= 2,
            Ok(fds) => return Ok(fds),
            Err(_) => {
                let error = io::Error::last_os_error();
                return match error.raw_os_error() {
                    Some(0) | None => Ok(Vec::new()),
                    Some(_) => Err(error),
                };
            }
        }
    }
}

fn listening_path(socket: &SocketFDInfo) -> Option<PathBuf> {
    let info = &socket.psi;
    if !matches!(info.soi_kind.into(), SocketInfoKind::Un)
        || i32::from(info.soi_options) & libc::SO_ACCEPTCONN == 0
    {
        return None;
    }
    // SAFETY: the kernel fills `pri_un` for sockets of kind `Un`, checked
    // above; its address is plain bytes, valid for any bit pattern.
    let address = unsafe { info.soi_proto.pri_un.unsi_addr.ua_sun };
    path_from_c_chars(&address.sun_path)
}

/// The path up to the first NUL, or all of `chars` if there is none: a socket
/// path that fills its field has no terminator. `None` if it is empty.
fn path_from_c_chars(chars: &[c_char]) -> Option<PathBuf> {
    let bytes: Vec<u8> = chars
        .iter()
        .take_while(|&&c| c != 0)
        .map(|c| c.to_ne_bytes()[0])
        .collect();
    (!bytes.is_empty()).then(|| PathBuf::from(OsString::from_vec(bytes)))
}
