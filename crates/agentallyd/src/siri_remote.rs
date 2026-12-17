//! The Siri Remote's button report, shared by the Linux and macOS drivers.
//!
//! The remote (Apple A2540) reports its thirteen buttons as a two-byte
//! bitmap in report `0xFB`, a bit set while held. This module turns two
//! consecutive bitmaps into presses and releases; the platform drivers only
//! fetch the bytes.

use std::time::{Duration, Instant};

use crate::driver::Input;

/// Bluetooth vendor id (Apple).
pub const VENDOR: u16 = 0x004C;
/// Product id of the Siri Remote (A2540).
pub const PRODUCT: u16 = 0x0314;
/// Report id of the button bitmap.
pub const REPORT_BUTTONS: u8 = 0xFB;
/// Feature report that makes the remote send button reports.
pub const ENABLE: [u8; 2] = [0xF0, 0xAF];

/// Every button as (byte index, bit mask, control name), in the order
/// presses and releases are emitted.
pub const BITS: [(usize, u8, &str); 13] = [
    (0, 0x01, "tv"),
    (0, 0x02, "volume_up"),
    (0, 0x04, "volume_down"),
    (0, 0x08, "select"),
    (0, 0x10, "power"),
    (0, 0x20, "siri"),
    (0, 0x40, "back"),
    (0, 0x80, "mute"),
    (1, 0x01, "play_pause"),
    (1, 0x02, "up"),
    (1, 0x04, "right"),
    (1, 0x08, "down"),
    (1, 0x10, "left"),
];

/// The two bitmap bytes of a button report, either framed with its report
/// id (`[0xFB, b0, b1]`, hidapi) or bare (`[b0, b1]`, a GATT value).
pub fn buttons(report: &[u8]) -> Option<[u8; 2]> {
    match *report {
        [REPORT_BUTTONS, b0, b1] | [b0, b1] => Some([b0, b1]),
        _ => None,
    }
}

/// Appends what changed from `prev` to `now`: releases first, then presses,
/// each in `BITS` order.
pub fn decode(prev: [u8; 2], now: [u8; 2], out: &mut Vec<Input>) {
    let was = |i: usize, m: u8| prev[i] & m != 0;
    let is = |i: usize, m: u8| now[i] & m != 0;
    for &(i, m, name) in &BITS {
        if was(i, m) && !is(i, m) {
            out.push(Input::Release(name));
        }
    }
    for &(i, m, name) in &BITS {
        if !was(i, m) && is(i, m) {
            out.push(Input::Press(name));
        }
    }
}

/// `hidutil --matching` for the remote's services on macOS.
pub const MATCHING: &str = r#"{"VendorID":76,"ProductID":788}"#;

/// The usages macOS acts on for the remote's buttons (page << 32 | usage):
/// select, up, down, left, right, back, tv, play_pause, siri, volume_up,
/// volume_down, mute, power (`docs/devices/SIRI_REMOTE.md`).
const MAPPED: [u64; 13] = [
    0xC00000080,
    0xC00000042,
    0xC00000043,
    0xC00000044,
    0xC00000045,
    0x100000086,
    0xC00000060,
    0xC000000CD,
    0xC00000004,
    0xC000000E9,
    0xC000000EA,
    0xC000000E2,
    0xC00000030,
];

/// A usage nothing acts on.
const UNUSED: u64 = 0xFF00000001;

/// The `UserKeyMapping` property for the remote's services on macOS: every
/// button to an unused usage (`0xFF00000001`) while agentally drives it
/// (`active`), so macOS no longer acts on it (seize does not stop that),
/// and nothing otherwise.
pub fn key_mapping_json(active: bool) -> String {
    let entries: Vec<String> = if active { &MAPPED[..] } else { &[] }
        .iter()
        .map(|src| {
            format!(
                r#"{{"HIDKeyboardModifierMappingSrc":{src},"HIDKeyboardModifierMappingDst":{UNUSED}}}"#
            )
        })
        .collect();
    format!(r#"{{"UserKeyMapping":[{}]}}"#, entries.join(","))
}

/// What to tell the user for macOS's answer to `IOHIDCheckAccess` for
/// listening to input (`IOHIDAccessType`: 0 granted, 1 denied, 2 unknown).
/// Without the permission the remote opens but delivers nothing.
pub fn access_error(access: u32) -> Option<String> {
    (access != 0).then(|| {
        "Input Monitoring is off for Agentally: turn it on in System Settings > \
         Privacy & Security > Input Monitoring, then run agentally stop and agentally start"
            .to_owned()
    })
}

/// How long a disconnected remote still counts as present. The remote drops
/// its link when idle (about every 15 s on Linux) and reconnects at once.
pub const BRIDGE: Duration = Duration::from_secs(30);

/// What a platform driver tells [`Link`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkEvent {
    /// The remote connected (`true`) or disconnected (`false`).
    Connected(bool),
    /// A button bitmap.
    Report([u8; 2]),
    /// Battery percentage.
    Battery(u8),
}

/// What the driver must do after a connect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkAction {
    /// Send the [`ENABLE`] feature report.
    Enable,
    /// Subscribe to button notifications again.
    Subscribe,
}

/// Connection state of the remote, shared by both drivers.
#[derive(Debug, Default)]
pub struct Link {
    connected: bool,
    last_seen: Option<Instant>,
    held: [u8; 2],
    battery: Option<u8>,
}

impl Link {
    /// Applies one event, appending the inputs it causes and what the driver
    /// has to do next.
    pub fn on(
        &mut self,
        ev: LinkEvent,
        now: Instant,
        inputs: &mut Vec<Input>,
        actions: &mut Vec<LinkAction>,
    ) {
        match ev {
            LinkEvent::Connected(true) => {
                if !self.connected {
                    self.connected = true;
                    self.last_seen = Some(now);
                    actions.push(LinkAction::Enable);
                    actions.push(LinkAction::Subscribe);
                }
            }
            LinkEvent::Connected(false) => {
                if self.connected {
                    self.connected = false;
                    self.last_seen = Some(now);
                    if self.held != [0, 0] {
                        self.held = [0, 0];
                        inputs.push(Input::Lost);
                    }
                }
            }
            LinkEvent::Report(now_held) => {
                decode(self.held, now_held, inputs);
                self.held = now_held;
            }
            LinkEvent::Battery(p) => self.battery = Some(p),
        }
    }

    /// Connected, or disconnected less than [`BRIDGE`] ago.
    pub fn present(&self, now: Instant) -> bool {
        self.connected
            || self
                .last_seen
                .is_some_and(|t| now.saturating_duration_since(t) < BRIDGE)
    }

    pub fn connected(&self) -> bool {
        self.connected
    }

    pub fn battery(&self) -> Option<u8> {
        self.battery
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentally_api::devices::SIRI_REMOTE;

    #[test]
    fn every_bit_is_a_catalog_control() {
        let mut names: Vec<&str> = BITS.iter().map(|b| b.2).collect();
        for n in &names {
            assert!(SIRI_REMOTE.control(n).is_some(), "{n}");
        }
        names.sort();
        names.dedup();
        assert_eq!(names.len(), BITS.len());
        assert_eq!(names.len(), SIRI_REMOTE.controls.len());
    }

    /// Feeds the capture's button lines through `decode` and checks each
    /// press is released before the next press.
    fn replay(capture: &str) {
        let mut prev = [0u8; 2];
        let mut presses = Vec::new();
        let mut held: Vec<&str> = Vec::new();
        for line in capture.lines().filter(|l| l.contains(" fb buttons ")) {
            let hex: Vec<u8> = line
                .split("buttons ")
                .nth(1)
                .unwrap()
                .split_whitespace()
                .take(2)
                .map(|h| u8::from_str_radix(h, 16).unwrap())
                .collect();
            let now = [hex[0], hex[1]];
            let mut out = Vec::new();
            decode(prev, now, &mut out);
            for i in out {
                match i {
                    Input::Press(n) => {
                        assert!(held.is_empty(), "{n} pressed while {held:?} held");
                        held.push(n);
                        presses.push(n);
                    }
                    Input::Release(n) => {
                        assert!(held.contains(&n), "release of {n} not held");
                        held.retain(|h| *h != n);
                    }
                    other => panic!("unexpected {other:?}"),
                }
            }
            prev = now;
        }
        assert!(held.is_empty());
        assert_eq!(
            presses,
            [
                "select",
                "up",
                "down",
                "left",
                "right",
                "back",
                "tv",
                "play_pause",
                "siri",
                "volume_up",
                "volume_down",
                "mute"
            ]
        );
    }

    #[test]
    fn replays_the_linux_capture() {
        replay(include_str!("../../../fixtures/siri_remote/linux-gatt.txt"));
    }

    #[test]
    fn replays_the_macos_capture() {
        replay(include_str!(
            "../../../fixtures/siri_remote/macos-iohid.txt"
        ));
    }

    fn step(prev: [u8; 2], now: [u8; 2]) -> Vec<Input> {
        let mut out = Vec::new();
        decode(prev, now, &mut out);
        out
    }

    #[test]
    fn chord_releases_each_bit_once() {
        let p = |v: Vec<Input>| format!("{v:?}");
        assert_eq!(
            p(step([0x08, 0], [0x08, 0x02])),
            p(vec![Input::Press("up")])
        );
        assert_eq!(
            p(step([0x08, 0x02], [0, 0x02])),
            p(vec![Input::Release("select")])
        );
        assert_eq!(p(step([0, 0x02], [0, 0])), p(vec![Input::Release("up")]));
    }

    #[test]
    fn buttons_accepts_both_framings() {
        assert_eq!(buttons(&[0xFB, 0x08, 0x00]), Some([0x08, 0]));
        assert_eq!(buttons(&[0x08, 0x00]), Some([0x08, 0]));
        assert_eq!(buttons(&[0xFC, 1, 2]), None);
        assert_eq!(buttons(&[1]), None);
    }

    fn on(l: &mut Link, ev: LinkEvent, t: Instant) -> (Vec<Input>, Vec<LinkAction>) {
        let (mut i, mut a) = (Vec::new(), Vec::new());
        l.on(ev, t, &mut i, &mut a);
        (i, a)
    }

    #[test]
    fn link_connect_asks_for_enable_then_subscribe() {
        let mut l = Link::default();
        let (i, a) = on(&mut l, LinkEvent::Connected(true), Instant::now());
        assert!(i.is_empty());
        assert_eq!(a, [LinkAction::Enable, LinkAction::Subscribe]);
        assert!(l.connected());
        let (i, a) = on(&mut l, LinkEvent::Connected(true), Instant::now());
        assert!(i.is_empty() && a.is_empty());
    }

    #[test]
    fn link_reports_decode() {
        let (mut l, t) = (Link::default(), Instant::now());
        on(&mut l, LinkEvent::Connected(true), t);
        let (i, _) = on(&mut l, LinkEvent::Report([0x08, 0]), t);
        assert_eq!(i, [Input::Press("select")]);
        let (i, _) = on(&mut l, LinkEvent::Report([0, 0]), t);
        assert_eq!(i, [Input::Release("select")]);
    }

    #[test]
    fn link_disconnect_while_held_is_lost_once() {
        let (mut l, t) = (Link::default(), Instant::now());
        on(&mut l, LinkEvent::Connected(true), t);
        on(&mut l, LinkEvent::Report([0x08, 0]), t);
        let (i, _) = on(&mut l, LinkEvent::Connected(false), t);
        assert_eq!(i, [Input::Lost]);
        let (i, _) = on(&mut l, LinkEvent::Connected(false), t);
        assert!(i.is_empty());
        on(&mut l, LinkEvent::Connected(true), t);
        let (i, _) = on(&mut l, LinkEvent::Report([0, 0]), t);
        assert!(i.is_empty());
    }

    #[test]
    fn link_disconnect_with_nothing_held_is_silent() {
        let (mut l, t) = (Link::default(), Instant::now());
        on(&mut l, LinkEvent::Connected(true), t);
        let (i, _) = on(&mut l, LinkEvent::Connected(false), t);
        assert!(i.is_empty());
    }

    #[test]
    fn link_reconnect_repeats_enable_and_subscribe() {
        let (mut l, t) = (Link::default(), Instant::now());
        on(&mut l, LinkEvent::Connected(true), t);
        on(&mut l, LinkEvent::Connected(false), t);
        let (_, a) = on(&mut l, LinkEvent::Connected(true), t);
        assert_eq!(a, [LinkAction::Enable, LinkAction::Subscribe]);
    }

    #[test]
    fn link_present_bridges_idle_reconnects() {
        let (mut l, t) = (Link::default(), Instant::now());
        assert!(!l.present(t));
        on(&mut l, LinkEvent::Connected(true), t);
        assert!(l.present(t + Duration::from_secs(100)));
        on(&mut l, LinkEvent::Connected(false), t);
        assert!(l.present(t + Duration::from_secs(29)));
        assert!(!l.present(t + Duration::from_secs(31)));
    }

    #[test]
    fn key_mapping_maps_all_thirteen_to_nothing() {
        let v: serde_json::Value = serde_json::from_str(&key_mapping_json(true)).unwrap();
        let list = v["UserKeyMapping"].as_array().unwrap();
        assert_eq!(list.len(), 13);
        let sources: Vec<u64> = list
            .iter()
            .map(|m| m["HIDKeyboardModifierMappingSrc"].as_u64().unwrap())
            .collect();
        assert_eq!(
            sources,
            [
                0xC00000080,
                0xC00000042,
                0xC00000043,
                0xC00000044,
                0xC00000045,
                0x100000086,
                0xC00000060,
                0xC000000CD,
                0xC00000004,
                0xC000000E9,
                0xC000000EA,
                0xC000000E2,
                0xC00000030,
            ]
        );
        for m in list {
            assert_eq!(
                m["HIDKeyboardModifierMappingDst"].as_u64(),
                Some(0xFF00000001)
            );
        }
        let matching: serde_json::Value = serde_json::from_str(MATCHING).unwrap();
        assert_eq!(matching["VendorID"], 76);
        assert_eq!(matching["ProductID"], 788);
    }

    #[test]
    fn key_mapping_off_is_empty() {
        assert_eq!(key_mapping_json(false), r#"{"UserKeyMapping":[]}"#);
    }

    #[test]
    fn access_error_only_when_not_granted() {
        let text = "Input Monitoring is off for Agentally: turn it on in System Settings > \
                    Privacy & Security > Input Monitoring, then run agentally stop and \
                    agentally start";
        assert_eq!(access_error(0), None);
        assert_eq!(access_error(1).as_deref(), Some(text));
        assert_eq!(access_error(2).as_deref(), Some(text));
    }

    #[test]
    fn link_battery_is_kept() {
        let (mut l, t) = (Link::default(), Instant::now());
        assert_eq!(l.battery(), None);
        on(&mut l, LinkEvent::Battery(82), t);
        assert_eq!(l.battery(), Some(82));
    }
}
