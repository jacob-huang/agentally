//! The SikaiCase PicoKey's key reports, shared by the Linux and macOS
//! drivers (`picokey_driver.rs`).
//!
//! Over USB the PicoKey is `514c:8850` (a Jieli chip). Its interface 3 is a
//! keyboard, mouse and consumer-control device. With the factory key
//! settings the push-to-talk key sends LeftCtrl+LeftGUI, Yes sends Enter, No
//! sends Backspace, and each knob click sends Volume Up (clockwise) or
//! Volume Down, pressed and released at once. This module turns those raw
//! reports into presses, releases and turns; the drivers only fetch them.
//! See `docs/devices/PICOKEY.md`.

use crate::driver::Input;

/// USB vendor id (Jieli Technology).
pub const VENDOR: u16 = 0x514C;
/// USB product id. Jieli's generic composite id, so agentally uses a
/// PicoKey only once it has been set up.
pub const PRODUCT: u16 = 0x8850;
/// The keyboard, mouse and consumer-control interface.
pub const INTERFACE: i32 = 3;

const REPORT_KEYBOARD: u8 = 1;
const REPORT_CONSUMER: u8 = 3;
/// LeftCtrl | LeftGUI: what the push-to-talk key holds.
const TALK_MODIFIERS: u8 = 0x09;
const KEY_ENTER: u8 = 0x28;
const KEY_BACKSPACE: u8 = 0x2A;
const VOLUME_UP: u16 = 0xE9;
const VOLUME_DOWN: u16 = 0xEA;

/// `hidutil --matching` for every device with the PicoKey's ids on macOS.
pub const MATCHING: &str = r#"{"VendorID":20812,"ProductID":34896}"#;

/// `hidutil --matching` for the PicoKey at this USB location (IOKit's
/// `LocationID`), so another gadget with Jieli's generic ids keeps its keys;
/// every device with the ids when the location is unknown.
pub fn matching(location: Option<u32>) -> String {
    match location {
        Some(l) => format!(r#"{{"VendorID":{VENDOR},"ProductID":{PRODUCT},"LocationID":{l}}}"#),
        None => MATCHING.to_owned(),
    }
}

/// What the factory keys send (usage page << 32 | usage), which the key
/// mapping on macOS keeps from the desktop: LeftCtrl and LeftGUI
/// (push-to-talk), Enter (Yes), Backspace (No), Volume Up and Down (knob).
pub const MAPPED: [u64; 6] = [
    0x7000000E0,
    0x7000000E3,
    0x700000028,
    0x70000002A,
    0xC000000E9,
    0xC000000EA,
];

/// The keys, in the order their presses and releases are emitted.
const KEYS: [&str; 3] = ["talk", "yes", "no"];

/// Turns interface 3's input reports (report id first) into inputs.
#[derive(Debug, Default)]
pub struct Decoder {
    /// Held keys, as bits in `KEYS` order.
    held: u8,
    /// The consumer usage of the last consumer report.
    consumer: u16,
}

impl Decoder {
    /// Appends what `report` changed: releases first, then presses, each
    /// in `KEYS` order; or a knob step. Other reports (the mouse) and
    /// short ones are ignored.
    pub fn report(&mut self, report: &[u8], out: &mut Vec<Input>) {
        match *report {
            [REPORT_KEYBOARD, mods, _, ref keys @ ..] => {
                let has = |k: u8| keys.contains(&k);
                let now = u8::from(mods & TALK_MODIFIERS != 0)
                    | u8::from(has(KEY_ENTER)) << 1
                    | u8::from(has(KEY_BACKSPACE)) << 2;
                self.keys(now, out);
            }
            [REPORT_CONSUMER, lo, hi, ..] => {
                let usage = u16::from_le_bytes([lo, hi]);
                if usage != self.consumer {
                    match usage {
                        VOLUME_UP => out.push(Input::Turn("knob", 1)),
                        VOLUME_DOWN => out.push(Input::Turn("knob", -1)),
                        _ => {}
                    }
                }
                self.consumer = usage;
            }
            _ => {}
        }
    }

    /// The device went away: `Lost` if a key was held, and a fresh state.
    pub fn lost(&mut self, out: &mut Vec<Input>) {
        if self.held != 0 {
            out.push(Input::Lost);
        }
        *self = Decoder::default();
    }

    fn keys(&mut self, now: u8, out: &mut Vec<Input>) {
        let was = self.held;
        for (i, name) in KEYS.iter().enumerate() {
            if was & 1 << i != 0 && now & 1 << i == 0 {
                out.push(Input::Release(name));
            }
        }
        for (i, name) in KEYS.iter().enumerate() {
            if was & 1 << i == 0 && now & 1 << i != 0 {
                out.push(Input::Press(name));
            }
        }
        self.held = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentally_api::devices::PICOKEY;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn feed(d: &mut Decoder, report: &str) -> Vec<Input> {
        let mut out = Vec::new();
        d.report(&hex(report), &mut out);
        out
    }

    #[test]
    fn every_control_is_in_the_catalog() {
        for name in ["talk", "yes", "no", "knob"] {
            let c = PICOKEY.control(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(c.turns, name == "knob", "{name}");
        }
        assert_eq!(PICOKEY.controls.len(), 4);
        const { assert!(!PICOKEY.lights && !PICOKEY.battery && !PICOKEY.settings) };
    }

    #[test]
    fn replays_the_capture() {
        let capture = include_str!("../../../fixtures/picokey/linux-hidraw.txt");
        let mut d = Decoder::default();
        let mut got = Vec::new();
        for line in capture.lines().filter(|l| !l.starts_with('#')) {
            let report = line.split_whitespace().nth(2).unwrap();
            got.extend(feed(&mut d, report));
        }
        let keys = [
            Input::Press("talk"),
            Input::Release("talk"),
            Input::Press("yes"),
            Input::Release("yes"),
            Input::Press("no"),
            Input::Release("no"),
        ];
        let mut want = Vec::new();
        for (cw, acw) in [(4, 4), (5, 3)] {
            want.extend(keys);
            want.extend(std::iter::repeat_n(Input::Turn("knob", 1), cw));
            want.extend(std::iter::repeat_n(Input::Turn("knob", -1), acw));
        }
        assert_eq!(got, want);
    }

    #[test]
    fn chord_of_talk_and_yes() {
        let mut d = Decoder::default();
        assert_eq!(feed(&mut d, "010900000000000000"), [Input::Press("talk")]);
        assert_eq!(feed(&mut d, "010900280000000000"), [Input::Press("yes")]);
        assert_eq!(feed(&mut d, "010000280000000000"), [Input::Release("talk")]);
        assert_eq!(feed(&mut d, "010000000000000000"), [Input::Release("yes")]);
    }

    #[test]
    fn talk_needs_both_modifiers_clear() {
        let mut d = Decoder::default();
        assert_eq!(feed(&mut d, "010900000000000000"), [Input::Press("talk")]);
        assert!(feed(&mut d, "010100000000000000").is_empty());
        assert_eq!(feed(&mut d, "010000000000000000"), [Input::Release("talk")]);
    }

    #[test]
    fn releases_come_before_presses() {
        let mut d = Decoder::default();
        feed(&mut d, "010000280000000000");
        assert_eq!(
            feed(&mut d, "0100002a0000000000"),
            [Input::Release("yes"), Input::Press("no")]
        );
    }

    #[test]
    fn knob_steps_on_change_only() {
        let mut d = Decoder::default();
        assert_eq!(feed(&mut d, "03e900"), [Input::Turn("knob", 1)]);
        assert!(feed(&mut d, "03e900").is_empty());
        assert_eq!(feed(&mut d, "03ea00"), [Input::Turn("knob", -1)]);
        assert!(feed(&mut d, "030000").is_empty());
    }

    #[test]
    fn lost_only_when_something_held() {
        let mut d = Decoder::default();
        let mut out = Vec::new();
        d.lost(&mut out);
        assert!(out.is_empty());
        feed(&mut d, "010900000000000000");
        d.lost(&mut out);
        assert_eq!(out, [Input::Lost]);
        assert!(feed(&mut d, "010000000000000000").is_empty());
    }

    #[test]
    fn ignores_other_reports() {
        let mut d = Decoder::default();
        for r in ["020100000000", "01", "03e9", ""] {
            assert!(feed(&mut d, r).is_empty(), "{r}");
        }
    }

    #[test]
    fn matching_names_the_picokey() {
        let v: serde_json::Value = serde_json::from_str(MATCHING).unwrap();
        assert_eq!(v["VendorID"], 0x514C);
        assert_eq!(v["ProductID"], 0x8850);
    }

    #[test]
    fn matching_names_one_picokey_by_its_location() {
        assert_eq!(
            matching(Some(0x2131000)),
            r#"{"VendorID":20812,"ProductID":34896,"LocationID":34803712}"#
        );
        // Location unknown: every device with these ids.
        assert_eq!(matching(None), MATCHING);
    }

    #[test]
    fn key_mapping_silences_every_key() {
        let json = crate::hidutil::key_mapping_json(&MAPPED, true);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let list = v["UserKeyMapping"].as_array().unwrap();
        let src: Vec<u64> = list
            .iter()
            .map(|e| e["HIDKeyboardModifierMappingSrc"].as_u64().unwrap())
            .collect();
        // LeftCtrl, LeftGUI, Enter, Backspace, Volume Up, Volume Down.
        assert_eq!(
            src,
            [
                0x7000000E0,
                0x7000000E3,
                0x700000028,
                0x70000002A,
                0xC000000E9,
                0xC000000EA
            ]
        );
        for e in list {
            assert_eq!(e["HIDKeyboardModifierMappingDst"], crate::hidutil::UNUSED);
        }
    }
}
