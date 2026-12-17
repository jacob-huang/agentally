//! The Siri Remote on macOS, through hidapi (IOKit).
//!
//! macOS enables the remote itself and delivers its button report `0xFB`
//! on the buttons device (usage page `0x0C`, usage `0x01`), but only to a
//! process with the Input Monitoring permission: without it the device
//! opens and stays silent. macOS also acts on the buttons (volume, Siri,
//! TV) through its own service, which hidapi's exclusive open (seize) does
//! not hold. So while agentally drives the remote, a `UserKeyMapping` on
//! the remote's services (set with `hidutil`) maps every button to a usage
//! nothing acts on, and release clears it. The mapping lives on the
//! services, which a reconnect re-creates, so every open sets it again. A
//! probe never maps. No battery: IOKit does not publish it.
//! See `docs/devices/SIRI_REMOTE.md`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use agentally_api::devices::{self, DeviceKind};
use agentally_api::{AgentState, Status};
use agentally_hid::InputReader;

use crate::device::Settings;
use crate::driver::{Driver, Input, POLL};
use crate::hub::Hub;
use crate::siri_remote::{self as remote, Link, LinkEvent};

/// Usage page and usage of the remote's buttons device (Consumer Control).
const BUTTONS: (u16, u16) = (0x0C, 0x01);
/// `kIOHIDRequestTypeListenEvent`: reading input devices (Input Monitoring).
const LISTEN_EVENT: u32 = 1;
const HIDUTIL: &str = "/usr/bin/hidutil";
/// Reports read in one poll at most, so a stream cannot starve the loop.
const READS_PER_POLL: usize = 16;
/// After a failed read IOKit may still list the remote for a while: `open`
/// waits this long, so the loop's retry paces the reopening (each one a HID
/// enumeration and a `hidutil` run).
const REOPEN_AFTER: Duration = Duration::from_secs(1);

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOHIDCheckAccess(request: u32) -> u32;
    fn IOHIDRequestAccess(request: u32) -> bool;
}

/// Whether macOS was asked to prompt for Input Monitoring: at most once per
/// process.
static REQUESTED: AtomicBool = AtomicBool::new(false);

/// What to tell the user if this process may not read input devices; the
/// first time, also asks macOS to prompt for it (which lists Agentally
/// under Input Monitoring).
fn access() -> Option<String> {
    // SAFETY: takes and returns plain integers.
    let e = remote::access_error(unsafe { IOHIDCheckAccess(LISTEN_EVENT) })?;
    if !REQUESTED.swap(true, Ordering::Relaxed) {
        // SAFETY: as above; the answer comes later, through the check.
        unsafe { IOHIDRequestAccess(LISTEN_EVENT) };
    }
    Some(e)
}

/// Runs `/usr/bin/hidutil` with `args`.
fn run_hidutil(args: &[&str]) -> Result<(), String> {
    let out = std::process::Command::new(HIDUTIL)
        .args(args)
        .output()
        .map_err(|e| format!("{HIDUTIL}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    Err(if said.is_empty() {
        format!("{HIDUTIL}: {}", out.status)
    } else {
        said
    })
}

/// What a logged failure was about (see [`SiriRemote::note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Open,
    Map,
}

pub struct SiriRemote {
    stop: Arc<AtomicBool>,
    /// Answers `present` only: never opens, never maps.
    probe: bool,
    reader: Option<InputReader>,
    link: Link,
    /// The key mapping is set (and release clears it).
    mapped: bool,
    /// "Siri Remote: reading its buttons" was logged (once per driver, not
    /// on every reconnect).
    announced: bool,
    device_error: Option<String>,
    /// When a read last failed (the remote went away).
    read_failed: Option<Instant>,
    /// Failures already logged, by operation, so one that repeats on every
    /// retry is logged once; an operation's are forgotten when it succeeds.
    logged: Vec<(Op, String)>,
    /// Runs `hidutil` with these arguments; tests record them instead.
    hidutil: fn(&[&str]) -> Result<(), String>,
}

impl SiriRemote {
    pub fn new(stop: Arc<AtomicBool>) -> SiriRemote {
        SiriRemote {
            stop,
            probe: false,
            reader: None,
            link: Link::default(),
            mapped: false,
            announced: false,
            device_error: None,
            read_failed: None,
            logged: Vec::new(),
            hidutil: run_hidutil,
        }
    }

    /// For asking `present` only.
    pub fn probe() -> SiriRemote {
        SiriRemote {
            probe: true,
            ..SiriRemote::new(Arc::new(AtomicBool::new(false)))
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

    fn set_mapping(&self, active: bool) -> Result<(), String> {
        let json = remote::key_mapping_json(active);
        (self.hidutil)(&["property", "--matching", remote::MATCHING, "--set", &json])
    }

    /// Keeps the remote's buttons from macOS. A probe never maps.
    fn map(&mut self) {
        if self.probe {
            return;
        }
        match self.set_mapping(true) {
            Ok(()) => {
                self.mapped = true;
                self.done(Op::Map);
            }
            Err(e) => self.note(
                Op::Map,
                format!("Apple TV Siri Remote: cannot keep its buttons from macOS ({e})"),
            ),
        }
    }

    /// Gives the buttons back to macOS, if they were taken.
    fn unmap(&mut self) {
        if !self.mapped {
            return;
        }
        self.mapped = false;
        if let Err(e) = self.set_mapping(false) {
            log!("Siri Remote: cannot give its buttons back to macOS ({e})");
        }
    }

    /// Whether `open` still waits after a failed read.
    fn backing_off(&self, now: Instant) -> bool {
        self.read_failed
            .is_some_and(|t| now.saturating_duration_since(t) < REOPEN_AFTER)
    }

    /// Feeds one event to the link, appending its inputs. The link's
    /// actions (enable, subscribe) are for Linux: macOS enables the remote
    /// itself.
    fn on(&mut self, ev: LinkEvent, now: Instant, out: &mut Vec<Input>) {
        self.link.on(ev, now, out, &mut Vec::new());
    }
}

impl Driver for SiriRemote {
    fn kind(&self) -> &'static DeviceKind {
        &devices::SIRI_REMOTE
    }

    /// Open: the link's answer. Otherwise whether its HID devices are
    /// there now, through the link too, so a short gap is bridged the same
    /// way.
    fn present(&mut self) -> bool {
        let now = Instant::now();
        if self.reader.is_none() {
            let here = agentally_hid::present(remote::VENDOR, remote::PRODUCT);
            self.on(LinkEvent::Connected(here), now, &mut Vec::new());
        }
        self.link.present(now)
    }

    fn open(&mut self, _hub: &Hub) -> Result<bool, String> {
        if self.reader.is_some() {
            return Ok(true);
        }
        if self.probe || self.stop.load(Ordering::Relaxed) || self.backing_off(Instant::now()) {
            return Ok(false);
        }
        if let Some(e) = access() {
            self.device_error = Some(e.clone());
            self.note(Op::Open, format!("Apple TV Siri Remote: {e}"));
            return Ok(false);
        }
        self.device_error = None;
        let (page, usage) = BUTTONS;
        let reader = match InputReader::open(remote::VENDOR, remote::PRODUCT, page, usage) {
            Ok(Some(r)) => r,
            // Not connected: the loop asks again.
            Ok(None) => return Ok(false),
            Err(e) => {
                self.note(
                    Op::Open,
                    format!("Apple TV Siri Remote: cannot open its buttons ({e})"),
                );
                return Ok(false);
            }
        };
        self.done(Op::Open);
        if !self.announced {
            log!("Siri Remote: reading its buttons");
            self.announced = true;
        }
        self.reader = Some(reader);
        self.map();
        self.on(LinkEvent::Connected(true), Instant::now(), &mut Vec::new());
        Ok(true)
    }

    fn is_open(&self) -> bool {
        self.reader.is_some()
    }

    fn poll(&mut self, _hub: &Hub, now: Instant, out: &mut Vec<Input>) -> Result<(), String> {
        let mut buf = [0u8; 64];
        let mut timeout = POLL.as_millis() as i32;
        for _ in 0..READS_PER_POLL {
            let Some(r) = self.reader.as_mut() else {
                return Ok(());
            };
            match r.read(&mut buf, timeout) {
                Ok(0) => return Ok(()),
                Ok(n) => {
                    if let Some(b) = remote::buttons(&buf[..n]) {
                        self.on(LinkEvent::Report(b), now, out);
                    }
                }
                // Gone (disconnected): held controls are lost, and the
                // loop opens (and maps) it again once it is back, a second
                // later at the earliest.
                Err(_) => {
                    self.reader = None;
                    self.read_failed = Some(Instant::now());
                    self.on(LinkEvent::Connected(false), now, out);
                    return Ok(());
                }
            }
            timeout = 0;
        }
        Ok(())
    }

    fn configure(&mut self, _cfg: &agentally_config::Config, _settings: &Settings) {}

    fn show(&mut self, _cfg: &agentally_config::Config, _agent: AgentState) {}

    /// Connected: the link, with short gaps bridged (see [`remote::BRIDGE`]),
    /// as menus take `connected == false` for "no device" and hide the
    /// sessions.
    fn fill_status(&self, s: &mut Status) {
        s.connected = self.link.present(Instant::now());
        s.device_error = self.device_error.clone();
    }

    fn release(&mut self, _hub: &Hub) {
        self.reader = None;
        self.unmap();
        self.link = Link::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    use crate::driver::Driver;
    use crate::hub::Hub;
    use crate::siri_remote::{key_mapping_json, MATCHING};

    thread_local! {
        static CALLS: RefCell<Vec<Vec<String>>> = const { RefCell::new(Vec::new()) };
    }

    /// A `hidutil` runner that only records its arguments.
    fn record(args: &[&str]) -> Result<(), String> {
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
        ["property", "--matching", MATCHING, "--set"]
            .iter()
            .map(|a| a.to_string())
            .chain([key_mapping_json(active)])
            .collect()
    }

    fn hub() -> Hub {
        Hub::new(agentally_config::Config::builtin())
    }

    #[test]
    fn release_clears_the_mapping() {
        let mut r = SiriRemote::new(Arc::new(AtomicBool::new(false)));
        r.hidutil = record;
        // What `open` does once the buttons device is open.
        r.map();
        assert_eq!(calls(), [set(true)]);
        r.release(&hub());
        assert_eq!(calls(), [set(true), set(false)]);
        // Cleared once: a second release has nothing to clear.
        r.release(&hub());
        assert_eq!(calls().len(), 2);
    }

    #[test]
    fn a_read_error_holds_off_reopening_for_a_second() {
        let mut r = SiriRemote::new(Arc::new(AtomicBool::new(false)));
        r.hidutil = record;
        let t = Instant::now();
        assert!(!r.backing_off(t));
        r.read_failed = Some(t);
        assert!(r.backing_off(t + Duration::from_millis(999)));
        assert!(!r.backing_off(t + Duration::from_secs(1)));
        // Within it, open looks for nothing and maps nothing.
        r.read_failed = Some(Instant::now());
        assert_eq!(r.open(&hub()), Ok(false));
        assert!(!r.is_open());
        assert!(calls().is_empty());
    }

    #[test]
    fn connected_bridges_a_short_gap() {
        let mut r = SiriRemote::new(Arc::new(AtomicBool::new(false)));
        let t = Instant::now();
        r.on(LinkEvent::Connected(true), t, &mut Vec::new());
        r.on(LinkEvent::Connected(false), t, &mut Vec::new());
        let mut s = Status::default();
        r.fill_status(&mut s);
        assert!(s.connected);
        // Never connected: not connected.
        let mut s = Status::default();
        SiriRemote::new(Arc::new(AtomicBool::new(false))).fill_status(&mut s);
        assert!(!s.connected);
    }

    #[test]
    fn probe_never_maps() {
        let mut p = SiriRemote::probe();
        p.hidutil = record;
        p.present();
        p.map();
        p.release(&hub());
        assert!(calls().is_empty());
    }
}
