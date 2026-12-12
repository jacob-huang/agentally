//! The on-device key table (`01 06 50`) and the standard HID reports it
//! produces. Pure logic.
//!
//! The firmware types from this table whenever agentallyd is not driving the
//! keys: before the first heartbeat, after an idle handoff, and when the
//! daemon is not running. agentallyd never writes it (it is the user's
//! fallback and Ulanzi Studio may rewrite it). It reads it to describe the
//! fallback (`agentally keys`) and to tell which control woke the unit after a
//! handoff, so that press can count as a gesture instead of being lost.
//!
//! Entry kinds (OURS, docs/PROTOCOL.md section 5): `0x02` keyboard usage,
//! `0x03` modifier bitmask, `0x07` mouse (button N+1, `05`/`06` wheel).
//! Reports on interface 2: `03 mods 00 k1..k6` keyboard, `02 buttons x y
//! wheel pan` mouse, `01 usage16` consumer.

use agentally_api::Button;
use agentally_proto::{Control, EntryKind, KeyEntry, MouseCode};

/// Bindings of controls 0..5, `None` until read.
pub type Table = [Option<Vec<KeyEntry>>; 6];

/// What a control's binding (or a report) puts on the wire, comparable
/// between the two.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Output {
    mods: u8,
    keys: Vec<u8>,
    buttons: u8,
    wheel: i8,
    consumer: u16,
}

impl Output {
    fn is_empty(&self) -> bool {
        *self == Output::default()
    }
}

/// The report a binding produces while the control is held (the last report
/// of a combo, with all keys down).
pub fn binding_output(entries: &[KeyEntry]) -> Output {
    let mut o = Output::default();
    for e in entries {
        match e.kind {
            EntryKind::Keyboard => o.keys.push(e.code),
            EntryKind::System => o.mods |= e.code,
            EntryKind::Mouse => match e.mouse_code() {
                Some(MouseCode::WheelUp) => o.wheel = 1,
                Some(MouseCode::WheelDown) => o.wheel = -1,
                Some(m) => o.buttons |= m.report_bit().unwrap_or(0),
                None => {}
            },
            EntryKind::Other(_) => {}
        }
    }
    o.keys.sort_unstable();
    o.keys.dedup();
    o
}

/// Decode one interface 2 report; `None` for an unknown report id.
pub fn report_output(r: &[u8]) -> Option<Output> {
    let mut o = Output::default();
    match *r.first()? {
        0x03 if r.len() >= 3 => {
            o.mods = r[1];
            o.keys = r[3..].iter().copied().filter(|&k| k != 0).collect();
            o.keys.sort_unstable();
            o.keys.dedup();
        }
        0x02 if r.len() >= 2 => {
            o.buttons = r[1] & 0x1F;
            o.wheel = r.get(4).map_or(0, |&w| w as i8).signum();
        }
        0x01 if r.len() >= 3 => o.consumer = u16::from_le_bytes([r[1], r[2]]),
        _ => return None,
    }
    Some(o)
}

/// An all-up report: the end of a press.
pub fn is_release(r: &[u8]) -> bool {
    report_output(r).is_some_and(|o| o.is_empty())
}

fn button(c: Control) -> Option<Button> {
    match c {
        Control::Key1 => Some(Button::Key1),
        Control::Key2 => Some(Button::Key2),
        Control::Key3 => Some(Button::Key3),
        Control::KnobPress => Some(Button::Knob),
        Control::KnobRight | Control::KnobLeft => None,
    }
}

/// The push control whose binding produces `out`, if exactly one control's
/// does (several controls bound alike cannot be told apart).
fn owner(table: &Table, out: &Output) -> Option<Button> {
    if out.is_empty() {
        return None;
    }
    let mut hits = Control::ALL.iter().filter(|c| {
        table[c.index() as usize]
            .as_ref()
            .is_some_and(|e| binding_output(e) == *out)
    });
    let c = hits.next()?;
    if hits.next().is_some() {
        return None;
    }
    button(*c)
}

/// Push controls whose press can be recognised from its native report.
pub fn recognisable(table: &Table) -> Vec<Button> {
    Control::ALL
        .iter()
        .filter_map(|c| {
            let e = table[c.index() as usize].as_ref()?;
            owner(table, &binding_output(e))
        })
        .collect()
}

/// A wake press found in a batch of native reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wake {
    pub button: Button,
    /// The batch also holds its release (a quick tap).
    pub released: bool,
}

/// Which push control produced a batch of native reports. A combo arrives
/// as several reports (modifier first), so any report in the batch may be
/// the identifying one.
pub fn wake(table: &Table, reports: &[Vec<u8>]) -> Option<Wake> {
    let (i, button) = reports
        .iter()
        .enumerate()
        .find_map(|(i, r)| owner(table, &report_output(r)?).map(|b| (i, b)))?;
    Some(Wake {
        button,
        released: reports[i + 1..].iter().any(|r| is_release(r)),
    })
}

/// Name of a keyboard usage (HID page 7), in agentally's key-name style.
pub fn usage_name(code: u8) -> String {
    const PUNCT: [&str; 13] = [
        "Minus",
        "Equal",
        "BracketLeft",
        "BracketRight",
        "Backslash",
        "NonUSHash",
        "Semicolon",
        "Apostrophe",
        "Grave",
        "Comma",
        "Period",
        "Slash",
        "CapsLock",
    ];
    const NAV: [&str; 13] = [
        "PrintScreen",
        "ScrollLock",
        "Pause",
        "Insert",
        "Home",
        "PageUp",
        "Delete",
        "End",
        "PageDown",
        "Right",
        "Left",
        "Down",
        "Up",
    ];
    match code {
        0x00 => "none".into(),
        0x01 => "ErrorRollOver (ignored by the OS)".into(),
        0x04..=0x1D => ((b'A' + code - 0x04) as char).to_string(),
        0x1E..=0x26 => ((b'1' + code - 0x1E) as char).to_string(),
        0x27 => "0".into(),
        0x28 => "Enter".into(),
        0x29 => "Escape".into(),
        0x2A => "Backspace".into(),
        0x2B => "Tab".into(),
        0x2C => "Space".into(),
        0x2D..=0x39 => PUNCT[(code - 0x2D) as usize].into(),
        0x3A..=0x45 => format!("F{}", code - 0x3A + 1),
        0x46..=0x52 => NAV[(code - 0x46) as usize].into(),
        0x65 => "Menu".into(),
        0x68..=0x73 => format!("F{}", code - 0x68 + 13),
        0x7F => "Mute".into(),
        0x80 => "VolumeUp".into(),
        0x81 => "VolumeDown".into(),
        _ => format!("0x{code:02x}"),
    }
}

/// A binding as a shortcut, e.g. `Super+E`, `Mouse button 4`, `Wheel down`.
pub fn describe(entries: &[KeyEntry]) -> String {
    if entries.is_empty() {
        return "nothing".into();
    }
    let mut parts: Vec<String> = Vec::new();
    for e in entries.iter().filter(|e| e.kind == EntryKind::System) {
        for (bit, name) in [
            (0x01, "Ctrl"),
            (0x02, "Shift"),
            (0x04, "Alt"),
            (0x08, "Super/Cmd"),
            (0x10, "RightCtrl"),
            (0x20, "RightShift"),
            (0x40, "RightAlt"),
            (0x80, "RightSuper/Cmd"),
        ] {
            if e.code & bit != 0 {
                parts.push(name.into());
            }
        }
    }
    for e in entries.iter().filter(|e| e.kind != EntryKind::System) {
        parts.push(match e.kind {
            EntryKind::Keyboard => usage_name(e.code),
            EntryKind::Mouse => match e.mouse_code() {
                Some(MouseCode::Button(n)) => format!("Mouse button {n}"),
                Some(MouseCode::WheelUp) => "Wheel up".into(),
                Some(MouseCode::WheelDown) => "Wheel down".into(),
                None => format!("mouse 0x{:02x}", e.code),
            },
            _ => format!("type 0x{:02x} code 0x{:02x}", e.kind.byte(), e.code),
        });
    }
    parts.join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kb(c: u8) -> KeyEntry {
        KeyEntry::keyboard(c)
    }
    fn mods(m: u8) -> KeyEntry {
        KeyEntry::from_bytes(0x03, m)
    }
    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }
    /// Our unit on 2026-12-09: Super+E, ErrorRollOver, Escape, then
    /// ErrorRollOver on the knob.
    fn ours() -> Table {
        [
            Some(vec![mods(0x08), kb(0x08)]),
            Some(vec![kb(0x01)]),
            Some(vec![kb(0x29)]),
            Some(vec![kb(0x01)]),
            Some(vec![kb(0x01)]),
            Some(vec![kb(0x01)]),
        ]
    }

    #[test]
    fn describes_bindings() {
        let t = ours();
        let d: Vec<String> = t.iter().map(|e| describe(e.as_ref().unwrap())).collect();
        assert_eq!(d[0], "Super/Cmd+E");
        assert_eq!(d[1], "ErrorRollOver (ignored by the OS)");
        assert_eq!(d[2], "Escape");
        assert_eq!(
            describe(&[KeyEntry::mouse(MouseCode::WheelDown)]),
            "Wheel down"
        );
        assert_eq!(describe(&[mods(0x05), kb(0x06)]), "Ctrl+Alt+C");
        assert_eq!(usage_name(0x68), "F13");
        assert_eq!(usage_name(0x46), "PrintScreen");
        assert_eq!(usage_name(0x52), "Up");
    }

    #[test]
    fn recognises_only_unique_bindings() {
        assert_eq!(recognisable(&ours()), vec![Button::Key1, Button::Key3]);
        // Factory table: every control distinct.
        let factory: Table = [0x01, 0x28, 0x29, 0x46, 0x4F, 0x2A].map(|c| Some(vec![kb(c)]));
        assert_eq!(
            recognisable(&factory),
            vec![Button::Key1, Button::Key2, Button::Key3, Button::Knob]
        );
        let unread: Table = Default::default();
        assert!(recognisable(&unread).is_empty());
    }

    #[test]
    fn finds_the_wake_press_in_a_batch() {
        let t = ours();
        // Super+E: modifier first, then modifier and key (PROTOCOL.md 1).
        let press = vec![
            hex("03 08 00 00 00 00 00 00 00"),
            hex("03 08 00 08 00 00 00 00 00"),
        ];
        assert_eq!(
            wake(&t, &press),
            Some(Wake {
                button: Button::Key1,
                released: false
            })
        );
        let mut tap = press.clone();
        tap.extend([
            hex("03 08 00 00 00 00 00 00 00"),
            hex("03 00 00 00 00 00 00 00 00"),
        ]);
        assert_eq!(
            wake(&t, &tap),
            Some(Wake {
                button: Button::Key1,
                released: true
            })
        );
        assert_eq!(
            wake(&t, &[hex("03 00 00 29 00 00 00 00 00")])
                .unwrap()
                .button,
            Button::Key3
        );
        // ErrorRollOver is shared by four controls: wake only.
        assert_eq!(wake(&t, &[hex("03 00 00 01 00 00 00 00 00")]), None);
        assert!(is_release(&hex("03 00 00 00 00 00 00 00 00")));
        assert!(!is_release(&hex("03 08 00 00 00 00 00 00 00")));
        assert!(is_release(&hex("02 00 00 00 00 00")));
    }

    #[test]
    fn mouse_bindings_match_mouse_reports() {
        let mut t = ours();
        t[2] = Some(vec![KeyEntry::mouse(MouseCode::Button(4))]);
        assert_eq!(
            wake(&t, &[hex("02 08 00 00 00 00")]).unwrap().button,
            Button::Key3
        );
    }
}
