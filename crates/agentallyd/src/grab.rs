//! Exclusive hold (EVIOCGRAB) of the receiver's standard input devices
//! (interface 2: keyboard, mouse, consumer control) while agentallyd runs.
//!
//! In vendor mode the firmware sends nothing there, but after an idle
//! handoff the wake press is typed from the on-device key table (Super+E,
//! Escape, Enter …). With the grab the desktop never sees it; agentallyd still
//! reads the same reports on hidraw. The kernel drops the grab when the
//! process exits, so the firmware fallback works whenever agentallyd is not
//! running.

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// `_IOW('E', 0x90, int)`.
const EVIOCGRAB: libc::c_ulong = 0x4004_4590;

pub struct Grab {
    devices: Vec<(PathBuf, File)>,
}

/// evdev nodes created from a hidraw node: the HID device's
/// `input/inputN/eventM` children in sysfs.
fn event_nodes(hidraw: &str) -> Result<Vec<PathBuf>, String> {
    let name = Path::new(hidraw)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| n.starts_with("hidraw"))
        .ok_or_else(|| format!("{hidraw} is not a hidraw node"))?;
    let inputs = Path::new("/sys/class/hidraw")
        .join(name)
        .join("device/input");
    let mut out = Vec::new();
    for input in std::fs::read_dir(&inputs)
        .map_err(|e| format!("{}: {e}", inputs.display()))?
        .flatten()
    {
        for ev in std::fs::read_dir(input.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let n = ev.file_name();
            if n.to_string_lossy().starts_with("event") {
                out.push(Path::new("/dev/input").join(n));
            }
        }
    }
    out.sort();
    if out.is_empty() {
        return Err(format!("no input devices under {}", inputs.display()));
    }
    Ok(out)
}

impl Grab {
    /// Grab every input device of the hidraw node `hidraw`. Fails as a whole
    /// (holding nothing) if any of them cannot be grabbed.
    pub fn open(hidraw: &str) -> Result<Grab, String> {
        let mut devices = Vec::new();
        for path in event_nodes(hidraw)? {
            let f = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
                .open(&path)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            // SAFETY: EVIOCGRAB takes an int argument by value on an open evdev fd.
            if unsafe { libc::ioctl(f.as_raw_fd(), EVIOCGRAB, 1 as libc::c_int) } != 0 {
                return Err(format!(
                    "{}: grab failed: {}",
                    path.display(),
                    std::io::Error::last_os_error()
                ));
            }
            devices.push((path, f));
        }
        Ok(Grab { devices })
    }

    pub fn paths(&self) -> Vec<String> {
        self.devices
            .iter()
            .map(|(p, _)| p.display().to_string())
            .collect()
    }

    /// Discard queued events so the kernel buffers stay empty.
    pub fn drain(&mut self) {
        let mut buf = [0u8; 24 * 32];
        for (_, f) in &mut self.devices {
            while matches!(f.read(&mut buf), Ok(n) if n > 0) {}
        }
    }
}
