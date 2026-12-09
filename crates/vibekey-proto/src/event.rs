//! Vendor key events: while the host keeps sending heartbeats, the device stops sending HID key codes and reports physical controls instead.
//!
//! \[CONFIRMED] The frame is `8b 10 <action> <pressed> <index>`: `frame[2]` is a logical action number
//! and must not be treated as an HID key code; `frame[3]` is pressed (1) / released (0); `frame[4]` is the control index.
//!
//! \[CONFIRMED 2026-10-16 Linux] The three keys and the knob press each produce a press / release pair; a knob turn
//! produces **one frame with `pressed = 1` per detent and no release frame**. Observed action numbers: keys 1–3 are `0x6f`–`0x71`,
//! knob press `0x6e`, right turn `0x72`, left turn `0x73`; the host routes by index only, and action numbers are for diagnostics.

use crate::Control;

/// One physical control event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VendorKeyEvent {
    /// Which control.
    pub control: Control,
    /// `true` for press, `false` for release. A knob turn is one frame per detent, a press with no release.
    pub pressed: bool,
    /// The device's logical action number (`frame[2]`), for diagnostics only; not used for routing.
    pub action: u8,
}

impl VendorKeyEvent {
    /// Parse a vendor key event; `None` if the frame is not one or a field is out of range.
    pub fn decode(frame: &[u8]) -> Option<VendorKeyEvent> {
        if frame.len() < 5 || frame[0] & 0x1F != 0x0B || frame[1] != 0x10 || frame[3] > 1 {
            return None;
        }
        let control = Control::from_index(frame[4]).ok()?;
        Some(VendorKeyEvent {
            control,
            pressed: frame[3] == 1,
            action: frame[2],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_press_and_release_by_physical_index() {
        assert_eq!(
            VendorKeyEvent::decode(&[0x8B, 0x10, 0x02, 0x01, 0x04]),
            Some(VendorKeyEvent {
                control: Control::KnobRight,
                pressed: true,
                action: 0x02
            })
        );
        assert_eq!(
            VendorKeyEvent::decode(&[0x8B, 0x10, 0x00, 0x00, 0x00]),
            Some(VendorKeyEvent {
                control: Control::Key1,
                pressed: false,
                action: 0x00
            })
        );
        assert_eq!(
            VendorKeyEvent::decode(&[0x8B, 0x10, 0x00, 0x02, 0x00]),
            None
        );
        assert_eq!(
            VendorKeyEvent::decode(&[0x8B, 0x10, 0x00, 0x01, 0x06]),
            None
        );
        assert_eq!(
            VendorKeyEvent::decode(&[0x8B, 0x11, 0x00, 0x01, 0x00]),
            None
        );
        assert_eq!(VendorKeyEvent::decode(&[0x8B, 0x10, 0x00, 0x01]), None);
    }
}
