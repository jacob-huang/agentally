//! Ulanzi Studio and vibekeyd both want the receiver, and Studio rewrites the
//! key table whenever it connects. While Studio runs, vibekeyd leaves the
//! receiver alone, asks the user to quit Studio, and goes on once it has.

use std::process::{Child, Command, Stdio};

/// Name of Studio's main process (`Ulanzi Studio.app/Contents/MacOS/UlanziDeck`).
const PROCESS: &[u8] = b"UlanziDeck";
pub const CONFLICT: &str = "Ulanzi Studio is running; quit it so vibekey can use the receiver";
const MESSAGE: &str =
    "Ulanzi Studio is running, and only one program can use the Vibe Key at a time.\n\n\
    Please quit Ulanzi Studio. vibekey starts by itself as soon as it has closed.";

/// Whether Ulanzi Studio is running.
pub fn is_running() -> bool {
    // SAFETY: the first call only counts; the second writes at most the size
    // given. `proc_name` writes at most the size given.
    unsafe {
        let count = libc::proc_listallpids(std::ptr::null_mut(), 0);
        // Room for processes started between the two calls.
        let mut pids = vec![0 as libc::pid_t; count.max(0) as usize + 64];
        let n = libc::proc_listallpids(
            pids.as_mut_ptr().cast(),
            size_of_val(&pids[..]) as libc::c_int,
        );
        pids.truncate(n.max(0) as usize);
        pids.into_iter().any(|pid| {
            let mut name = [0u8; 64];
            let n = libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32);
            n > 0 && &name[..n as usize] == PROCESS
        })
    }
}

/// Shows one dialog per conflict and closes it when the conflict ends.
pub struct Guard {
    asked: bool,
    dialog: Option<Child>,
    show: fn() -> Option<Child>,
}

impl Default for Guard {
    fn default() -> Guard {
        Guard {
            asked: false,
            dialog: None,
            show: dialog,
        }
    }
}

impl Guard {
    /// Call with whether the receiver is here and Studio is running.
    pub fn update(&mut self, conflict: bool) {
        if conflict && !self.asked {
            self.asked = true;
            eprintln!("{CONFLICT}");
            self.dialog = (self.show)();
        } else if !conflict && self.asked {
            eprintln!("Ulanzi Studio no longer in the way");
            self.close();
            self.asked = false;
        } else if let Some(d) = self.dialog.as_mut() {
            // Dismissed: reap it, and do not ask again for this conflict.
            if !matches!(d.try_wait(), Ok(None)) {
                self.dialog = None;
            }
        }
    }

    fn close(&mut self) {
        if let Some(mut d) = self.dialog.take() {
            let _ = d.kill();
            let _ = d.wait();
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.close();
    }
}

fn dialog() -> Option<Child> {
    Command::new("/usr/bin/osascript")
        .args(["-e", "on run argv", "-e"])
        .arg("display dialog (item 1 of argv) with title \"vibekey\" buttons {\"OK\"} default button 1 with icon caution")
        .args(["-e", "end run", MESSAGE])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| eprintln!("cannot show the Ulanzi Studio dialog: {e}"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_once_per_conflict_and_closes_the_dialog() {
        let show = || Command::new("/bin/sleep").arg("60").spawn().ok();
        let mut g = Guard {
            asked: false,
            dialog: None,
            show,
        };
        g.update(false);
        assert!(g.dialog.is_none());
        g.update(true);
        let first = g.dialog.as_ref().unwrap().id();
        g.update(true);
        assert_eq!(
            g.dialog.as_ref().unwrap().id(),
            first,
            "still the same dialog"
        );
        g.update(false);
        assert!(g.dialog.is_none(), "closed once Studio is gone");
        g.update(true);
        assert!(g.dialog.is_some(), "a new conflict asks again");
        // Dismissed by the user: not shown again for the same conflict.
        g.dialog.as_mut().unwrap().kill().unwrap();
        g.dialog.as_mut().unwrap().wait().unwrap();
        g.update(true);
        g.update(true);
        assert!(g.dialog.is_none());
    }
}
