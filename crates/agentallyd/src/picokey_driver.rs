//! The SikaiCase PicoKey over USB, on Linux and macOS, through hidapi.
//!
//! agentally reads interface 3 (keyboard, mouse, consumer control) and
//! decodes it with `picokey.rs`. While the PicoKey is the active device its
//! keys must not reach the desktop. On Linux, [`Grab`] holds the interface's
//! evdev nodes, which the kernel lets go when agentallyd exits. On macOS
//! only root may seize a keyboard, so agentally opens it shared and a
//! `hidutil` key mapping on its services keeps its keys from the desktop
//! (see `hidutil.rs`); release clears it, and unplugging drops it. Reading
//! needs the Input Monitoring permission. Nothing is ever written to the
//! PicoKey, and it has no lights or battery level to show.
//! See `docs/devices/PICOKEY.md`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use agentally_api::devices::{self, DeviceKind};
use agentally_api::{AgentState, Status};
use agentally_hid::{FeatureError, InputReader};

use crate::device::Settings;
use crate::driver::{Driver, Input, POLL};
use crate::grab::Grab;
use crate::hub::Hub;
use crate::picokey::{self as pk, Decoder};

/// Usage page and usage of interface 3's keyboard collection, for systems
/// that do not report interface numbers.
const KEYBOARD: (u16, u16) = (0x01, 0x06);
/// Reports read in one poll at most, so a stream cannot starve the loop.
const READS_PER_POLL: usize = 16;
/// After a failed read the system may still list the PicoKey for a moment:
/// `open` waits this long, so the loop's retry paces the reopening.
const REOPEN_AFTER: Duration = Duration::from_secs(1);
/// How often a failed hold is tried again. The event nodes' permissions can
/// arrive a moment after the hidraw node's, and until the hold works every
/// key also reaches the desktop.
const HOLD_RETRY: Duration = Duration::from_secs(2);

/// The device error when this user may not open the hidraw node.
fn no_access_error() -> String {
    "cannot open the SikaiCase PicoKey: no access to its hidraw node (update or reinstall \
     agentally for its udev rule, or install packaging/linux/70-agentally.rules)"
        .to_owned()
}

/// The device error when the PicoKey cannot be opened for another reason.
fn open_failed_error(e: &str) -> String {
    let mut text = format!("cannot open the SikaiCase PicoKey ({e})");
    if e.contains("0xE00002E2") {
        // kIOReturnNotPermitted: macOS's privacy settings refused the open.
        text.push_str(
            "; in System Settings > Privacy & Security, allow Agentally under Accessibility \
             (and Input Monitoring, if listed)",
        );
    }
    text
}

/// The device error while the keys cannot be held from the desktop.
fn hold_error(e: &str) -> String {
    format!(
        "SikaiCase PicoKey: its keys also reach the desktop (cannot hold its input devices: {e})"
    )
}

/// Opens interface 3.
fn open_keys() -> Result<Option<InputReader>, FeatureError> {
    InputReader::open_interface(pk::VENDOR, pk::PRODUCT, pk::INTERFACE, KEYBOARD)
}

/// macOS: the Input Monitoring check; elsewhere nothing to check.
fn input_access() -> Option<String> {
    #[cfg(target_os = "macos")]
    return crate::input_access::access();
    #[cfg(not(target_os = "macos"))]
    None
}

/// What a logged failure was about (see [`PicoKey::note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Open,
    Grab,
}

pub struct PicoKey {
    stop: Arc<AtomicBool>,
    /// Answers `present` only: never opens.
    probe: bool,
    reader: Option<InputReader>,
    /// The open reader's hidapi path, for the hold.
    path: String,
    /// Holds the keys from the desktop while open.
    grab: Option<Grab>,
    /// Why the hold failed, while it does, and when it was tried.
    hold_failed: Option<(String, Instant)>,
    decoder: Decoder,
    /// "reading its keys" was logged (once per driver, not on every
    /// reconnect).
    announced: bool,
    device_error: Option<String>,
    /// When a read last failed (the PicoKey went away).
    read_failed: Option<Instant>,
    /// Failures already logged, by operation, so one that repeats on every
    /// retry is logged once; an operation's are forgotten when it succeeds.
    logged: Vec<(Op, String)>,
    /// What `open`, the hold and the permission check call; tests swap them.
    open_reader: fn() -> Result<Option<InputReader>, FeatureError>,
    grab_open: fn(&str) -> Result<Grab, String>,
    access: fn() -> Option<String>,
    /// Runs `hidutil` with these arguments; tests record them instead.
    #[cfg(target_os = "macos")]
    hidutil: fn(&[&str]) -> Result<(), String>,
    /// Where the open PicoKey is plugged in, so the key mapping covers it
    /// and no other device with its generic ids.
    #[cfg(target_os = "macos")]
    location: Option<u32>,
}

impl PicoKey {
    pub fn new(stop: Arc<AtomicBool>) -> PicoKey {
        PicoKey {
            stop,
            probe: false,
            reader: None,
            path: String::new(),
            grab: None,
            hold_failed: None,
            decoder: Decoder::default(),
            announced: false,
            device_error: None,
            read_failed: None,
            logged: Vec::new(),
            open_reader: open_keys,
            grab_open: Grab::open,
            access: input_access,
            #[cfg(target_os = "macos")]
            hidutil: crate::hidutil::run,
            #[cfg(target_os = "macos")]
            location: None,
        }
    }

    /// For asking `present` only.
    pub fn probe() -> PicoKey {
        PicoKey {
            probe: true,
            ..PicoKey::new(Arc::new(AtomicBool::new(false)))
        }
    }

    /// Logs a failure of `op` unless it was logged since `op` last succeeded.
    fn note(&mut self, op: Op, line: String) {
        if !self.logged.iter().any(|(o, l)| *o == op && *l == line) {
            log!("{line}");
            self.logged.push((op, line));
        }
    }

    /// `op` succeeded: its failures are logged again should they recur.
    fn done(&mut self, op: Op) {
        self.logged.retain(|(o, _)| *o != op);
    }

    /// Whether `open` still waits after a failed read.
    fn backing_off(&self, now: Instant) -> bool {
        self.read_failed
            .is_some_and(|t| now.saturating_duration_since(t) < REOPEN_AFTER)
    }

    /// Holds the keys from the desktop. Without the hold agentally still
    /// reads them, and they also reach the desktop: that is shown as the
    /// device error, and `poll` tries again (see [`HOLD_RETRY`]).
    fn hold(&mut self, path: &str, now: Instant) {
        match self.take_hold(path) {
            Ok(g) => {
                self.done(Op::Grab);
                self.grab = Some(g);
                self.hold_failed = None;
            }
            Err(e) => {
                let text = hold_error(&e);
                self.note(Op::Grab, text.clone());
                self.hold_failed = Some((text, now));
            }
        }
    }

    /// The hold: the grab, and on macOS the key mapping.
    fn take_hold(&self, path: &str) -> Result<Grab, String> {
        let grab = (self.grab_open)(path)?;
        #[cfg(target_os = "macos")]
        self.set_mapping(true)?;
        Ok(grab)
    }

    #[cfg(target_os = "macos")]
    fn set_mapping(&self, active: bool) -> Result<(), String> {
        let json = crate::hidutil::key_mapping_json(&pk::MAPPED, active);
        let matching = pk::matching(self.location);
        (self.hidutil)(&["property", "--matching", &matching, "--set", &json])
    }

    /// Handing the PicoKey back: on macOS its keys reach the desktop again.
    fn let_go(&mut self) {
        #[cfg(target_os = "macos")]
        if self.grab.is_some() {
            if let Err(e) = self.set_mapping(false) {
                log!("SikaiCase PicoKey: cannot give its keys back to macOS ({e})");
            }
        }
    }

    /// Whether a failed hold is due to be tried again.
    fn hold_due(&self, now: Instant) -> bool {
        self.hold_failed
            .as_ref()
            .is_some_and(|(_, t)| now.saturating_duration_since(*t) >= HOLD_RETRY)
    }

    /// The PicoKey went away or is handed back: held keys are lost.
    fn close(&mut self, out: &mut Vec<Input>) {
        self.reader = None;
        self.grab = None;
        self.hold_failed = None;
        self.decoder.lost(out);
    }
}

impl Driver for PicoKey {
    fn kind(&self) -> &'static DeviceKind {
        &devices::PICOKEY
    }

    fn present(&mut self) -> bool {
        self.reader.is_some()
            || agentally_hid::present_interface(pk::VENDOR, pk::PRODUCT, pk::INTERFACE, KEYBOARD)
    }

    fn open(&mut self, _hub: &Hub) -> Result<bool, String> {
        if self.reader.is_some() {
            return Ok(true);
        }
        if self.probe || self.stop.load(Ordering::Relaxed) || self.backing_off(Instant::now()) {
            return Ok(false);
        }
        if let Some(e) = (self.access)() {
            self.device_error = Some(e.clone());
            self.note(Op::Open, format!("SikaiCase PicoKey: {e}"));
            return Ok(false);
        }
        let reader = match (self.open_reader)() {
            Ok(Some(r)) => r,
            // Not plugged in: nothing is wrong; the loop asks again.
            Ok(None) => {
                self.device_error = None;
                return Ok(false);
            }
            Err(e) => {
                let text = match e {
                    FeatureError::NoAccess(_) => no_access_error(),
                    e => open_failed_error(&e.to_string()),
                };
                self.device_error = Some(text.clone());
                self.note(Op::Open, text);
                return Ok(false);
            }
        };
        self.done(Op::Open);
        self.device_error = None;
        #[cfg(target_os = "macos")]
        {
            self.location = reader.location_id();
        }
        if !self.announced {
            #[cfg(target_os = "macos")]
            match self.location {
                Some(l) => log!("SikaiCase PicoKey: reading its keys (USB location {l:#010x})"),
                None => log!("SikaiCase PicoKey: reading its keys (USB location unknown)"),
            }
            #[cfg(not(target_os = "macos"))]
            log!("SikaiCase PicoKey: reading its keys");
            self.announced = true;
        }
        self.path = reader.path().to_owned();
        self.reader = Some(reader);
        self.hold(&self.path.clone(), Instant::now());
        Ok(true)
    }

    fn is_open(&self) -> bool {
        self.reader.is_some()
    }

    fn poll(&mut self, _hub: &Hub, now: Instant, out: &mut Vec<Input>) -> Result<(), String> {
        if self.reader.is_some() && self.grab.is_none() && self.hold_due(now) {
            self.hold(&self.path.clone(), now);
        }
        let mut buf = [0u8; 64];
        let mut timeout = POLL.as_millis() as i32;
        for _ in 0..READS_PER_POLL {
            let Some(r) = self.reader.as_mut() else {
                return Ok(());
            };
            match r.read(&mut buf, timeout) {
                Ok(0) => break,
                Ok(n) => self.decoder.report(&buf[..n], out),
                // Unplugged: held keys are lost, and the loop opens it
                // again once it is back, a second later at the earliest.
                Err(_) => {
                    self.close(out);
                    self.read_failed = Some(Instant::now());
                    return Ok(());
                }
            }
            timeout = 0;
        }
        if let Some(g) = self.grab.as_mut() {
            g.drain();
        }
        Ok(())
    }

    fn configure(&mut self, _cfg: &agentally_config::Config, _settings: &Settings) {}

    fn show(&mut self, _cfg: &agentally_config::Config, _agent: AgentState) {}

    fn fill_status(&self, s: &mut Status) {
        s.connected = self.reader.is_some();
        s.device_error = self
            .device_error
            .clone()
            .or_else(|| self.hold_failed.as_ref().map(|(e, _)| e.clone()));
    }

    fn release(&mut self, _hub: &Hub) {
        self.let_go();
        self.close(&mut Vec::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hub() -> Hub {
        Hub::new(agentally_config::Config::builtin())
    }

    #[test]
    fn no_access_names_the_udev_rule() {
        assert_eq!(
            no_access_error(),
            "cannot open the SikaiCase PicoKey: no access to its hidraw node (update or reinstall \
             agentally for its udev rule, or install packaging/linux/70-agentally.rules)"
        );
    }

    #[test]
    fn probe_never_opens() {
        let mut p = PicoKey::probe();
        assert_eq!(p.open(&hub()), Ok(false));
        assert!(!p.is_open());
    }

    #[test]
    fn not_connected_until_open() {
        let mut s = Status::default();
        PicoKey::new(Arc::new(AtomicBool::new(false))).fill_status(&mut s);
        assert!(!s.connected);
        assert_eq!(s.device_error, None);
    }

    fn testing() -> PicoKey {
        let mut k = PicoKey::new(Arc::new(AtomicBool::new(false)));
        k.access = || None;
        #[cfg(target_os = "macos")]
        {
            k.hidutil = mapping::record;
        }
        k
    }

    fn error(k: &PicoKey) -> Option<String> {
        let mut s = Status::default();
        k.fill_status(&mut s);
        s.device_error
    }

    #[test]
    fn a_failed_open_is_shown_until_unplugged() {
        let mut k = testing();
        k.open_reader = || Err(FeatureError::Failed("busy".into()));
        assert_eq!(k.open(&hub()), Ok(false));
        assert_eq!(
            error(&k).as_deref(),
            Some("cannot open the SikaiCase PicoKey (busy)")
        );
        // Unplugged: nothing is wrong with a device that is not there.
        k.open_reader = || Ok(None);
        assert_eq!(k.open(&hub()), Ok(false));
        assert_eq!(error(&k), None);
    }

    #[test]
    fn a_refused_open_names_the_privacy_settings() {
        assert_eq!(
            open_failed_error("hid_open_path: failed to open IOHIDDevice (0xE00002E2)"),
            "cannot open the SikaiCase PicoKey (hid_open_path: failed to open IOHIDDevice \
             (0xE00002E2)); in System Settings > Privacy & Security, allow Agentally under \
             Accessibility (and Input Monitoring, if listed)"
        );
    }

    #[test]
    fn a_failed_hold_is_shown_and_retried() {
        let mut k = testing();
        k.grab_open = |_| Err("busy".into());
        let t = Instant::now();
        k.hold("/dev/hidraw11", t);
        assert_eq!(
            error(&k).as_deref(),
            Some(
                "SikaiCase PicoKey: its keys also reach the desktop (cannot hold its input \
                 devices: busy)"
            )
        );
        assert!(!k.hold_due(t + Duration::from_millis(1999)));
        assert!(k.hold_due(t + Duration::from_secs(2)));
        // Released: the hold is no longer wanted.
        k.release(&hub());
        assert_eq!(error(&k), None);
    }

    #[test]
    fn a_read_error_holds_off_reopening_for_a_second() {
        let mut k = PicoKey::new(Arc::new(AtomicBool::new(false)));
        let t = Instant::now();
        assert!(!k.backing_off(t));
        k.read_failed = Some(t);
        assert!(k.backing_off(t + Duration::from_millis(999)));
        assert!(!k.backing_off(t + Duration::from_secs(1)));
    }

    /// macOS keeps the keys from the desktop with a `hidutil` key mapping.
    #[cfg(target_os = "macos")]
    mod mapping {
        use super::*;
        use std::cell::RefCell;

        thread_local! {
            static CALLS: RefCell<Vec<Vec<String>>> = const { RefCell::new(Vec::new()) };
        }

        /// A `hidutil` runner that only records its arguments.
        pub fn record(args: &[&str]) -> Result<(), String> {
            CALLS.with(|c| {
                c.borrow_mut()
                    .push(args.iter().map(|a| a.to_string()).collect())
            });
            Ok(())
        }

        fn calls() -> Vec<Vec<String>> {
            CALLS.with(|c| c.borrow().clone())
        }

        fn set(active: bool) -> Vec<String> {
            set_at(None, active)
        }

        fn set_at(location: Option<u32>, active: bool) -> Vec<String> {
            ["property", "--matching", &pk::matching(location), "--set"]
                .iter()
                .map(|a| a.to_string())
                .chain([crate::hidutil::key_mapping_json(&pk::MAPPED, active)])
                .collect()
        }

        #[test]
        fn the_mapping_covers_only_the_open_picokey() {
            let mut k = testing();
            // Where the open PicoKey is plugged in (IOKit's LocationID).
            k.location = Some(0x2131000);
            k.hold("DevSrvsID:1", Instant::now());
            assert_eq!(calls(), [set_at(Some(0x2131000), true)]);
            k.release(&hub());
            assert_eq!(
                calls(),
                [
                    set_at(Some(0x2131000), true),
                    set_at(Some(0x2131000), false)
                ]
            );
        }

        #[test]
        fn the_hold_maps_the_keys_and_release_clears_it() {
            let mut k = testing();
            k.hold("DevSrvsID:1", Instant::now());
            assert_eq!(calls(), [set(true)]);
            assert_eq!(error(&k), None);
            k.release(&hub());
            assert_eq!(calls(), [set(true), set(false)]);
            // Cleared once: a second release has nothing to clear.
            k.release(&hub());
            assert_eq!(calls().len(), 2);
        }

        #[test]
        fn a_failed_mapping_is_shown_and_retried() {
            let mut k = testing();
            k.hidutil = |_| Err("hidutil: no services".into());
            let t = Instant::now();
            k.hold("DevSrvsID:1", t);
            assert_eq!(
                error(&k).as_deref(),
                Some(
                    "SikaiCase PicoKey: its keys also reach the desktop (cannot hold its input \
                     devices: hidutil: no services)"
                )
            );
            assert!(k.hold_due(t + Duration::from_secs(2)));
            // Nothing was mapped, so release clears nothing.
            k.hidutil = record;
            k.release(&hub());
            assert!(calls().is_empty());
        }
    }
}
