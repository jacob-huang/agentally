//! LED effect values and the user's original settings. The pattern per
//! agent state comes from the config (`[lights.<state>]`, docs/LIGHTS.md).
//!
//! The AU05 has four single-colour (light amber) LEDs: key 1 (top, voice),
//! key 2 (middle, confirm), key 3 (bottom, cancel) and the knob. Each can be
//! off (0), solid (1) or breathing (2) in Active/work mode.

pub const OFF: u8 = 0;
pub const SOLID: u8 = 1;
pub const BREATHE: u8 = 2;

/// `[key1, key2, key3, knob]`
pub type Pattern = [u8; 4];

/// In Active mode each LED shows its effect for `work_time` after a write to
/// it, then goes dark (10 ≈ a few seconds on 4.6.3). 255 keeps it lit
/// (verified on our unit), so steady patterns use it.
pub const WORK_TIME_STEADY: u8 = 255;

/// The user's own LED settings, restored on exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Original {
    pub kinds: Pattern,
    /// `None` when loaded from a file written before work times were saved.
    pub work_times: Option<[u8; 4]>,
}
