//! LED policy: agent state → effect per LED.
//!
//! The AU05 has four single-colour (light amber) LEDs: key 1 (top, voice),
//! key 2 (middle, confirm), key 3 (bottom, cancel) and the knob. Each can be
//! off (0), solid (1) or breathing (2) in Active/work mode. Patterns use the
//! keys' meaning: confirm and cancel breathe when an agent asks for a
//! decision, the voice key lights while recording, and the knob carries the
//! general activity.

use vibekey_api::AgentState;

pub const OFF: u8 = 0;
pub const SOLID: u8 = 1;
pub const BREATHE: u8 = 2;

/// `[key1, key2, key3, knob]`
pub type Pattern = [u8; 4];

/// In Active mode each LED shows its effect for `work_time` after a write to
/// it, then goes dark (10 ≈ a few seconds on 4.6.3). 255 keeps it lit
/// (verified on our unit), so LEDs that signal an agent use it.
pub const WORK_TIME_STEADY: u8 = 255;

/// The user's own LED settings, restored on exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Original {
    pub kinds: Pattern,
    /// `None` when loaded from a file written before work times were saved.
    pub work_times: Option<[u8; 4]>,
}

pub fn pattern(state: AgentState) -> Pattern {
    match state {
        // Decision needed: confirm + cancel + knob all breathe.
        AgentState::Waiting => [OFF, BREATHE, BREATHE, BREATHE],
        // Failed turn: cancel key solid, knob breathing.
        AgentState::Error => [OFF, OFF, SOLID, BREATHE],
        // Recording: voice key solid.
        AgentState::Listening => [SOLID, OFF, OFF, SOLID],
        // Busy: knob breathing only.
        AgentState::Working => [OFF, OFF, OFF, BREATHE],
        // Finished, unread: confirm key solid + knob solid.
        AgentState::Done => [OFF, SOLID, OFF, SOLID],
        // Quiet: knob solid only (as Studio's idle).
        AgentState::Idle => [OFF, OFF, OFF, SOLID],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_state_has_a_distinct_pattern() {
        let mut seen = std::collections::HashSet::new();
        for s in AgentState::ALL {
            assert!(seen.insert(pattern(s)), "{s:?} duplicates another pattern");
        }
    }
}
