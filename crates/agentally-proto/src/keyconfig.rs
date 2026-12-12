//! The device's programmable key table (`01 06 50`).
//!
//! ```text
//! read:  → 01 06 50 01 <index>
//!      ← 81 06 50 11 <index> 01 <num> (<type|sign<<7> <code>) ×num
//! write: → 01 06 50 04 <index> 01 <num> (<type|sign<<7> <code>) ×num
//!      ← 81 06 50 14 …                 access 0x14 = write acknowledged
//! ```
//!
//! \[CONFIRMED] Type `0x02` is the keyboard page (code = HID Usage ID), type `0x07` the mouse page
//! (code N = mouse button N+1, `0x05` / `0x06` = wheel up / down, no pointer movement).
//! \[INFERRED] The value range of type `0x03` (system / media page), what `num > 1` combinations actually do,
//! and the meaning of the `sign` bit are untested; this module keeps them as they are without interpreting them.
//! (On our unit, type `0x03` holds a modifier mask; see `docs/PROTOCOL.md`.)

use crate::Error;

/// Access byte of a read reply.
pub const ACCESS_READ_REPLY: u8 = 0x11;
/// Access byte of a write acknowledgement.
pub const ACCESS_WRITE_ACK: u8 = 0x14;
/// Most entries one control can hold (the vendor SDK's limit; combination behaviour untested).
pub const MAX_ENTRIES: usize = 4;
/// Highest readable index (6 and 7 exist but are unused).
pub const MAX_READ_INDEX: u8 = 7;
/// Highest writable index: only the six real controls.
pub const MAX_WRITE_INDEX: u8 = 5;

/// Entry type byte (sign bit removed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryKind {
    /// `0x02`: keyboard page; the code is an HID Usage ID.
    Keyboard,
    /// `0x03`: system / media page; value range untested.
    System,
    /// `0x07`: mouse page.
    Mouse,
    /// Any other type not seen before, kept as is.
    Other(u8),
}

impl EntryKind {
    /// Parse from the type byte, ignoring the sign bit.
    pub const fn from_byte(byte: u8) -> EntryKind {
        match byte & 0x7F {
            0x02 => EntryKind::Keyboard,
            0x03 => EntryKind::System,
            0x07 => EntryKind::Mouse,
            other => EntryKind::Other(other),
        }
    }

    /// Type byte (without the sign bit).
    pub const fn byte(self) -> u8 {
        match self {
            EntryKind::Keyboard => 0x02,
            EntryKind::System => 0x03,
            EntryKind::Mouse => 0x07,
            EntryKind::Other(b) => b & 0x7F,
        }
    }
}

/// Mouse-page code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseCode {
    /// Mouse buttons 1–5; \[INFERRED] 1–3 are left / right / middle, \[CONFIRMED] 4 and 5 tested.
    Button(u8),
    /// `0x05`.
    WheelUp,
    /// `0x06`.
    WheelDown,
}

impl MouseCode {
    /// Parse from the code; `0x07` and above are undefined.
    pub const fn from_code(code: u8) -> Option<MouseCode> {
        match code {
            0x00..=0x04 => Some(MouseCode::Button(code + 1)),
            0x05 => Some(MouseCode::WheelUp),
            0x06 => Some(MouseCode::WheelDown),
            _ => None,
        }
    }

    /// The code.
    pub const fn code(self) -> u8 {
        match self {
            MouseCode::Button(n) => n - 1,
            MouseCode::WheelUp => 0x05,
            MouseCode::WheelDown => 0x06,
        }
    }

    /// The button's bit in the button byte of the standard HID mouse report (report ID 0x02); the wheel has no bit.
    pub const fn report_bit(self) -> Option<u8> {
        match self {
            MouseCode::Button(n) => Some(1 << (n - 1)),
            _ => None,
        }
    }
}

/// One entry: type, code and sign bit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyEntry {
    /// Entry type.
    pub kind: EntryKind,
    /// Code; its meaning depends on the type.
    pub code: u8,
    /// Top bit of the type byte; meaning untested, kept as is.
    pub sign: bool,
}

impl KeyEntry {
    /// Keyboard-page entry.
    pub const fn keyboard(code: u8) -> KeyEntry {
        KeyEntry {
            kind: EntryKind::Keyboard,
            code,
            sign: false,
        }
    }

    /// Mouse-page entry.
    pub const fn mouse(code: MouseCode) -> KeyEntry {
        KeyEntry {
            kind: EntryKind::Mouse,
            code: code.code(),
            sign: false,
        }
    }

    /// Parse from the two wire bytes.
    pub const fn from_bytes(kind: u8, code: u8) -> KeyEntry {
        KeyEntry {
            kind: EntryKind::from_byte(kind),
            code,
            sign: kind & 0x80 != 0,
        }
    }

    /// The two wire bytes.
    pub const fn to_bytes(self) -> [u8; 2] {
        [
            self.kind.byte() | if self.sign { 0x80 } else { 0 },
            self.code,
        ]
    }

    /// Interpretation of a mouse-page entry; `None` for other pages or undefined codes.
    pub const fn mouse_code(self) -> Option<MouseCode> {
        match self.kind {
            EntryKind::Mouse => MouseCode::from_code(self.code),
            _ => None,
        }
    }
}

/// \[CONFIRMED] Keyboard-page codes confirmed writable: the null codes `0x00` / `0x01`, letters, digits, symbols, F1–F24, modifiers.
pub const fn is_allowed_keyboard_code(code: u8) -> bool {
    matches!(code, 0x00 | 0x01 | 0x04..=0x63 | 0x65 | 0x68..=0x73 | 0xE0..=0xE7)
}

/// Read request `01 06 50 01 <index>`.
pub fn read_request(index: u8) -> Result<[u8; 5], Error> {
    if index > MAX_READ_INDEX {
        return Err(Error::InvalidControl);
    }
    Ok([0x01, 0x06, 0x50, 0x01, index])
}

/// Write request `01 06 50 04 <index> 01 <num> …`.
///
/// Only the six real controls and 1–[`MAX_ENTRIES`] entries are allowed; keyboard-page codes are limited by [`is_allowed_keyboard_code`],
/// mouse-page codes to `0x00`–`0x06`; the system page and unknown types are not range-checked.
pub fn write_request(index: u8, entries: &[KeyEntry]) -> Result<Vec<u8>, Error> {
    if index > MAX_WRITE_INDEX {
        return Err(Error::InvalidControl);
    }
    if entries.is_empty() || entries.len() > MAX_ENTRIES {
        return Err(Error::InvalidEntries);
    }
    for entry in entries {
        let ok = match entry.kind {
            EntryKind::Keyboard => is_allowed_keyboard_code(entry.code),
            EntryKind::Mouse => MouseCode::from_code(entry.code).is_some(),
            EntryKind::System | EntryKind::Other(_) => true,
        };
        if !ok {
            return Err(Error::UnsupportedKey);
        }
    }
    let mut request = vec![0x01, 0x06, 0x50, 0x04, index, 0x01, entries.len() as u8];
    for entry in entries {
        request.extend_from_slice(&entry.to_bytes());
    }
    Ok(request)
}

/// Parsed read reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyConfigReply {
    /// Control index.
    pub index: u8,
    /// Entries; may be empty (not configured).
    pub entries: Vec<KeyEntry>,
}

/// Whether the frame is a key-table reply with the given access byte and index.
pub fn matches(frame: &[u8], access: u8, index: u8) -> bool {
    frame.len() >= 5
        && frame[0] & 0x1F == 0x01
        && frame[1] == 0x06
        && frame[2] == 0x50
        && frame[3] == access
        && frame[4] == index
}

/// Whether this is a write acknowledgement for the given index.
pub fn is_write_ack(frame: &[u8], index: u8) -> bool {
    matches(frame, ACCESS_WRITE_ACK, index)
}

/// Parse a read reply for any index (`81 06 50 11 …`).
pub fn parse_read_reply(frame: &[u8]) -> Result<KeyConfigReply, Error> {
    if frame.len() < 7 || frame[0] & 0x1F != 0x01 || frame[1] != 0x06 || frame[2] != 0x50 {
        return Err(Error::InvalidFrame);
    }
    if frame[3] != ACCESS_READ_REPLY || frame[5] != 0x01 {
        return Err(Error::InvalidEntries);
    }
    let count = frame[6] as usize;
    if count > 24 || 7 + count * 2 > frame.len() {
        return Err(Error::InvalidEntries);
    }
    let entries = (0..count)
        .map(|i| KeyEntry::from_bytes(frame[7 + i * 2], frame[8 + i * 2]))
        .collect();
    Ok(KeyConfigReply {
        index: frame[4],
        entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_kinds_ignore_sign_bit_and_round_trip() {
        assert_eq!(EntryKind::from_byte(0x82), EntryKind::Keyboard);
        assert_eq!(EntryKind::from_byte(0x07), EntryKind::Mouse);
        assert_eq!(EntryKind::from_byte(0x13), EntryKind::Other(0x13));
        let signed = KeyEntry::from_bytes(0x82, 0xE3);
        assert!(signed.sign);
        assert_eq!(signed.to_bytes(), [0x82, 0xE3]);
        assert_eq!(KeyEntry::keyboard(0x28).to_bytes(), [0x02, 0x28]);
        assert_eq!(
            KeyEntry::mouse(MouseCode::WheelDown).to_bytes(),
            [0x07, 0x06]
        );
    }

    #[test]
    fn mouse_codes_map_to_buttons_and_report_bits() {
        assert_eq!(MouseCode::from_code(0x03), Some(MouseCode::Button(4)));
        assert_eq!(MouseCode::Button(4).report_bit(), Some(0x08));
        assert_eq!(MouseCode::Button(5).report_bit(), Some(0x10));
        assert_eq!(MouseCode::Button(1).report_bit(), Some(0x01));
        assert_eq!(MouseCode::WheelUp.report_bit(), None);
        assert_eq!(MouseCode::from_code(0x07), None);
        for code in 0..=6u8 {
            assert_eq!(MouseCode::from_code(code).unwrap().code(), code);
        }
        assert_eq!(
            KeyEntry::from_bytes(0x07, 0x05).mouse_code(),
            Some(MouseCode::WheelUp)
        );
        assert_eq!(KeyEntry::keyboard(0x05).mouse_code(), None);
    }

    #[test]
    fn read_reply_validation_and_compound_entries() {
        let frame = [0x81, 6, 0x50, 0x11, 3, 1, 2, 0x82, 0xE3, 2, 0x28];
        assert!(matches(&frame, ACCESS_READ_REPLY, 3));
        assert!(!matches(&frame, ACCESS_WRITE_ACK, 3));
        assert!(!matches(&frame, ACCESS_READ_REPLY, 2));
        let reply = parse_read_reply(&frame).unwrap();
        assert_eq!(reply.index, 3);
        assert_eq!(
            reply.entries,
            vec![KeyEntry::from_bytes(0x82, 0xE3), KeyEntry::keyboard(0x28)]
        );
        assert_eq!(
            parse_read_reply(&frame[..frame.len() - 1]),
            Err(Error::InvalidEntries)
        );
        assert_eq!(
            parse_read_reply(&[0x81, 6, 0x50, 0x11, 0, 1, 25]),
            Err(Error::InvalidEntries)
        );
        assert_eq!(
            parse_read_reply(&[0x81, 6, 0x50, 0x14, 0, 1, 0]),
            Err(Error::InvalidEntries)
        );
        assert_eq!(
            parse_read_reply(&[0x06, 3, 0x0A, 0x11, 1, 0, 0]),
            Err(Error::InvalidFrame)
        );
        let empty = parse_read_reply(&[0x81, 6, 0x50, 0x11, 6, 1, 0]).unwrap();
        assert!(empty.entries.is_empty());
    }

    #[test]
    fn requests_restricted_to_real_controls_and_known_codes() {
        assert_eq!(read_request(7).unwrap(), [1, 6, 0x50, 1, 7]);
        assert_eq!(read_request(8), Err(Error::InvalidControl));
        assert_eq!(
            write_request(0, &[KeyEntry::keyboard(0x01)]).unwrap(),
            vec![1, 6, 0x50, 4, 0, 1, 1, 2, 1]
        );
        assert_eq!(
            write_request(0, &[KeyEntry::mouse(MouseCode::Button(4))]).unwrap(),
            vec![1, 6, 0x50, 4, 0, 1, 1, 7, 3]
        );
        let combo = [KeyEntry::keyboard(0xE0), KeyEntry::keyboard(0x06)];
        assert_eq!(
            write_request(1, &combo).unwrap()[6..],
            [2, 2, 0xE0, 2, 0x06]
        );
        assert_eq!(
            write_request(6, &[KeyEntry::keyboard(4)]),
            Err(Error::InvalidControl)
        );
        assert_eq!(write_request(0, &[]), Err(Error::InvalidEntries));
        assert_eq!(
            write_request(0, &[KeyEntry::keyboard(4); 5]),
            Err(Error::InvalidEntries)
        );
        assert_eq!(
            write_request(0, &[KeyEntry::keyboard(0xFF)]),
            Err(Error::UnsupportedKey)
        );
        assert_eq!(
            write_request(0, &[KeyEntry::keyboard(0x02)]),
            Err(Error::UnsupportedKey)
        );
        assert_eq!(
            write_request(
                0,
                &[KeyEntry {
                    kind: EntryKind::Mouse,
                    code: 0x07,
                    sign: false
                }]
            ),
            Err(Error::UnsupportedKey)
        );
        assert!(write_request(
            0,
            &[KeyEntry {
                kind: EntryKind::System,
                code: 0xE2,
                sign: false
            }]
        )
        .is_ok());
    }
}
