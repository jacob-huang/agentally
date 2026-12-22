//! The macOS Input Monitoring permission, which a driver that reads an input
//! device (the Siri Remote, the PicoKey) needs: without it the device opens
//! but delivers nothing.

/// What to tell the user for macOS's answer to `IOHIDCheckAccess` for
/// listening to input (`IOHIDAccessType`: 0 granted, 1 denied, 2 unknown).
pub fn access_error(access: u32) -> Option<String> {
    (access != 0).then(|| {
        "Input Monitoring is off for Agentally: turn it on in System Settings > \
         Privacy & Security > Input Monitoring, then run agentally stop and agentally start"
            .to_owned()
    })
}

#[cfg(target_os = "macos")]
mod macos {
    use std::sync::atomic::{AtomicBool, Ordering};

    /// `kIOHIDRequestTypeListenEvent`: reading input devices (Input Monitoring).
    const LISTEN_EVENT: u32 = 1;

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOHIDCheckAccess(request: u32) -> u32;
        fn IOHIDRequestAccess(request: u32) -> bool;
    }

    /// Whether macOS was asked to prompt for Input Monitoring: at most once
    /// per process.
    static REQUESTED: AtomicBool = AtomicBool::new(false);

    /// What to tell the user if this process may not read input devices; the
    /// first time, also asks macOS to prompt for it (which lists Agentally
    /// under Input Monitoring).
    pub fn access() -> Option<String> {
        // SAFETY: takes and returns plain integers.
        let e = super::access_error(unsafe { IOHIDCheckAccess(LISTEN_EVENT) })?;
        if !REQUESTED.swap(true, Ordering::Relaxed) {
            // SAFETY: as above; the answer comes later, through the check.
            unsafe { IOHIDRequestAccess(LISTEN_EVENT) };
        }
        Some(e)
    }
}

#[cfg(target_os = "macos")]
pub use macos::access;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_error_only_when_not_granted() {
        let text = "Input Monitoring is off for Agentally: turn it on in System Settings > \
                    Privacy & Security > Input Monitoring, then run agentally stop and \
                    agentally start";
        assert_eq!(access_error(0), None);
        assert_eq!(access_error(1).as_deref(), Some(text));
        assert_eq!(access_error(2).as_deref(), Some(text));
    }
}
