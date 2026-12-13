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

/// The record's breathing level for a `speed` in `[lights.<state>]`. The
/// level is the slowness: 0 breathes every 0.47 s, 1 0.67 s, 2 1.27 s
/// (the keypad's own), 3 2.3 s, 4 3.3 s, 5 4.3 s; 6 does not breathe, and
/// the firmware stores anything higher as 6 (camera, 2026-12-12). Speed 1
/// to 6 is level 5 to 0.
pub fn breathe_level(speed: u8) -> u8 {
    agentally_api::SPEED_MAX - speed.clamp(agentally_api::SPEED_MIN, agentally_api::SPEED_MAX)
}

#[cfg(test)]
mod speed_tests {
    #[test]
    fn speed_1_to_6_is_level_5_to_0() {
        let l: Vec<u8> = (1..=6).map(super::breathe_level).collect();
        assert_eq!(l, [5, 4, 3, 2, 1, 0]);
        assert_eq!(super::breathe_level(4), 2, "the keypad's own");
        for v in 1..=6 {
            assert_eq!(
                agentally_api::speed_of_level(super::breathe_level(v)),
                Some(v)
            );
        }
        assert_eq!(agentally_api::speed_of_level(6), None);
    }
}

/// The user's own LED settings, restored on exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Original {
    pub kinds: Pattern,
    /// `None` when loaded from a file written before work times were saved.
    pub work_times: Option<[u8; 4]>,
}

impl Original {
    /// What our unit had before agentally; used when a pattern was left by a
    /// version of agentally that did not mark it.
    pub const FACTORY: Original = Original {
        kinds: [BREATHE, BREATHE, BREATHE, SOLID],
        work_times: Some([10; 4]),
    };

    /// Key 1's work time while agentally drives the LEDs: a marker carrying the
    /// original effects. The receiver moves between computers (a KVM switch)
    /// without a chance to restore anything, and the next agentallyd must not
    /// take the pattern it finds for the user's own settings. Key 1's LED does
    /// not follow its per-LED fields in Active mode, so the value has no
    /// visible effect. `None` if the effects cannot be encoded.
    pub fn marker(&self) -> Option<u8> {
        let mut code = 0;
        for k in self.kinds {
            if k > BREATHE {
                return None;
            }
            code = code * 3 + k;
        }
        Some(MARKER_BASE + code)
    }

    /// The original effects in a marker read from key 1's work time.
    pub fn from_marker(work_time: u8) -> Option<Pattern> {
        let mut code = work_time.checked_sub(MARKER_BASE).filter(|c| *c < 81)?;
        let mut kinds = [OFF; 4];
        for k in kinds.iter_mut().rev() {
            *k = code % 3;
            code /= 3;
        }
        Some(kinds)
    }
}

/// Markers are 160 to 240 (3^4 effect combinations).
const MARKER_BASE: u8 = 160;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_round_trips_every_effect_combination() {
        let mut seen = std::collections::HashSet::new();
        for n in 0..81u8 {
            let kinds = [n / 27, n / 9 % 3, n / 3 % 3, n % 3];
            let m = Original {
                kinds,
                work_times: None,
            }
            .marker()
            .unwrap();
            assert!(m != WORK_TIME_STEADY && seen.insert(m));
            assert_eq!(Original::from_marker(m), Some(kinds));
        }
        for w in [0, 10, 159, 241, WORK_TIME_STEADY] {
            assert_eq!(Original::from_marker(w), None, "{w}");
        }
        assert_eq!(
            Original {
                kinds: [3, 0, 0, 0],
                work_times: None
            }
            .marker(),
            None
        );
    }
}
