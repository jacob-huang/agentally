//! The Siri Remote's button report, shared by the Linux and macOS drivers.
//!
//! The remote (Apple A2540) reports its thirteen buttons as a two-byte
//! bitmap in report `0xFB`, a bit set while held. This module turns two
//! consecutive bitmaps into presses and releases; the platform drivers only
//! fetch the bytes.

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
}
