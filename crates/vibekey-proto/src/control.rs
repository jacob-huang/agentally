//! The AU05's six physical controls and their numbers in the key table.
//!
//! \[CONFIRMED] Mapping of index 0–5 to controls and the factory key codes; indices 6 and 7 exist but are unused.

use crate::Error;

/// Physical control. `as u8` is its key-table index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Control {
    /// Key 1 (top).
    Key1 = 0,
    /// Key 2 (middle).
    Key2 = 1,
    /// Key 3 (bottom).
    Key3 = 2,
    /// Knob press.
    KnobPress = 3,
    /// Knob → turned right (clockwise).
    KnobRight = 4,
    /// Knob ← turned left (counter-clockwise).
    KnobLeft = 5,
}

impl Control {
    /// All six controls, in index order.
    pub const ALL: [Control; 6] = [
        Control::Key1,
        Control::Key2,
        Control::Key3,
        Control::KnobPress,
        Control::KnobRight,
        Control::KnobLeft,
    ];

    /// Factory key code (type 0x02). Key 1's `0x01` is ErrorRollOver, i.e. no usable code.
    pub const FACTORY_CODES: [u8; 6] = [0x01, 0x28, 0x29, 0x46, 0x4F, 0x2A];

    /// Key-table index.
    pub const fn index(self) -> u8 {
        self as u8
    }

    /// Control for an index; 6 and 7 are not usable controls.
    pub const fn from_index(index: u8) -> Result<Control, Error> {
        Ok(match index {
            0 => Control::Key1,
            1 => Control::Key2,
            2 => Control::Key3,
            3 => Control::KnobPress,
            4 => Control::KnobRight,
            5 => Control::KnobLeft,
            _ => return Err(Error::InvalidControl),
        })
    }

    /// Factory key code.
    pub const fn factory_code(self) -> u8 {
        Self::FACTORY_CODES[self as usize]
    }

    /// Whether this is a knob turn: a turn produces only a 0–10 ms pulse and cannot be "held".
    pub const fn is_rotation(self) -> bool {
        matches!(self, Control::KnobRight | Control::KnobLeft)
    }

    /// Display name (English only; halokey's translations were removed).
    pub fn name(self) -> String {
        match self {
            Control::Key1 => "Key 1".to_string(),
            Control::Key2 => "Key 2".to_string(),
            Control::Key3 => "Key 3".to_string(),
            Control::KnobPress => "Knob press".to_string(),
            Control::KnobRight => "Knob right".to_string(),
            Control::KnobLeft => "Knob left".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_round_trip_and_factory_codes() {
        for (i, control) in Control::ALL.iter().enumerate() {
            assert_eq!(control.index() as usize, i);
            assert_eq!(Control::from_index(i as u8), Ok(*control));
            assert_eq!(control.factory_code(), Control::FACTORY_CODES[i]);
        }
        assert_eq!(Control::from_index(6), Err(Error::InvalidControl));
        assert_eq!(Control::from_index(255), Err(Error::InvalidControl));
        assert!(Control::KnobRight.is_rotation());
        assert!(!Control::KnobPress.is_rotation());
    }
}
