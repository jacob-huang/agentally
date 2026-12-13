//! Which process reported a session, and the processes above it: the
//! indicators find the agent's window through them (a window belongs to one
//! of these processes: the terminal, the editor, Orca).

use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;

/// The processes a hook client runs under, and its terminal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Process {
    /// The client, then its parent, and so on up to (not including) PID 1.
    pub pids: Vec<u32>,
    /// The controlling terminal of the nearest process that has one, e.g.
    /// `/dev/pts/3` or `/dev/ttys003`.
    pub tty: Option<String>,
}

/// Enough for any real nesting; stops a loop in a broken process table.
const MAX_DEPTH: usize = 32;

/// The process on the other end of a local socket.
#[cfg(target_os = "linux")]
pub fn peer_pid(s: &UnixStream) -> Option<u32> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: a valid socket and a buffer of the size given.
    let r = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    (r == 0 && cred.pid > 0).then_some(cred.pid as u32)
}

#[cfg(target_os = "macos")]
pub fn peer_pid(s: &UnixStream) -> Option<u32> {
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: a valid socket and a buffer of the size given. SOL_LOCAL is 0.
    let r = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            0,
            libc::LOCAL_PEERPID,
            (&mut pid as *mut libc::pid_t).cast(),
            &mut len,
        )
    };
    (r == 0 && pid > 0).then_some(pid as u32)
}

/// Parent and controlling terminal of a process.
#[cfg(target_os = "linux")]
fn parent_and_tty(pid: u32) -> Option<(u32, Option<String>)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_stat(&stat)
}

/// `/proc/<pid>/stat`: after the command name in parentheses come state,
/// ppid, pgrp, session and tty_nr.
#[cfg(any(target_os = "linux", test))]
fn parse_stat(stat: &str) -> Option<(u32, Option<String>)> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    let ppid = f.get(1)?.parse().ok()?;
    let tty: u32 = f.get(4)?.parse().ok()?;
    let major = (tty >> 8) & 0xfff;
    let minor = (tty & 0xff) | ((tty >> 12) & 0xfff00);
    // Pseudo-terminals: majors 136 to 143.
    let name = (136..=143)
        .contains(&major)
        .then(|| format!("/dev/pts/{}", (major - 136) * 256 + minor));
    Some((ppid, name))
}

#[cfg(target_os = "macos")]
fn parent_and_tty(pid: u32) -> Option<(u32, Option<String>)> {
    // SAFETY: proc_bsdinfo is plain data; proc_pidinfo fills at most `size`.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let n = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    if n != size {
        // Not allowed for another user's process (Terminal's `login` runs
        // as root); the short form still gives the parent.
        return short_parent(pid).map(|pp| (pp, None));
    }
    let tty = (info.e_tdev != u32::MAX && info.e_tdev != 0)
        .then(|| {
            // SAFETY: devname returns a static buffer or null.
            let p = unsafe { libc::devname(info.e_tdev as libc::dev_t, libc::S_IFCHR) };
            (!p.is_null()).then(|| {
                let name = unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy();
                format!("/dev/{name}")
            })
        })
        .flatten();
    Some((info.pbi_ppid, tty))
}

#[cfg(target_os = "macos")]
fn short_parent(pid: u32) -> Option<u32> {
    // SAFETY: as above.
    let mut info: libc::proc_bsdshortinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdshortinfo>() as libc::c_int;
    let n = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDT_SHORTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdshortinfo).cast(),
            size,
        )
    };
    (n == size).then_some(info.pbsi_ppid)
}

/// The chain from `pid` up, and the nearest terminal.
pub fn chain(pid: u32) -> Process {
    let mut p = Process::default();
    let mut cur = pid;
    while cur > 1 && p.pids.len() < MAX_DEPTH && !p.pids.contains(&cur) {
        let Some((parent, tty)) = parent_and_tty(cur) else {
            break;
        };
        p.pids.push(cur);
        if p.tty.is_none() {
            p.tty = tty;
        }
        cur = parent;
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_gives_parent_and_pseudo_terminal() {
        // tty_nr 34819 = major 136, minor 3.
        let s = "4242 (claude (x)) S 4100 4242 4100 34819 4242 4194560 1 0";
        assert_eq!(parse_stat(s), Some((4100, Some("/dev/pts/3".into()))));
        let none = "77 (sh) S 1 77 77 0 -1 4194560";
        assert_eq!(parse_stat(none), Some((1, None)));
    }

    #[test]
    fn our_own_chain_reaches_up() {
        let p = chain(std::process::id());
        assert_eq!(p.pids.first(), Some(&std::process::id()));
        assert!(p.pids.len() >= 2, "{p:?}");
    }

    #[test]
    fn a_socket_pair_sees_this_process() {
        let (a, _b) = UnixStream::pair().unwrap();
        assert_eq!(peer_pid(&a), Some(std::process::id()));
    }
}
