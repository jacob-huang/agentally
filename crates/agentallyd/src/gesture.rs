//! Press/release and turn steps of named controls → gestures (tap, double,
//! hold, release, left, right, press_left, press_right). Controls are the
//! device catalog's names (`key1`, `knob`, `select`), so any device's
//! controls work. Pure; the caller supplies the clock
//! and says which gestures are bound, since that changes the timing:
//!
//! - with `double` bound, a tap waits `double_tap` for a second press;
//!   otherwise it fires on release;
//! - with `hold` bound, a press held for `hold` fires `hold` while still down
//!   and `release` on release, and no tap; otherwise a long press is a tap.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use agentally_api::Gesture;

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub hold: Duration,
    pub double_tap: Duration,
    pub debounce: Duration,
}

#[derive(Debug, Clone, Copy)]
enum State {
    Up {
        released: Option<Instant>,
    },
    Down {
        since: Instant,
        second: bool,
        held: bool,
        turned: bool,
    },
    /// Tapped once; waiting for a possible second press.
    Pending {
        until: Instant,
    },
}

pub struct Recognizer {
    timing: Timing,
    states: HashMap<&'static str, State>,
    /// A press dropped by the debounce; drop its release too.
    ignore_release: HashMap<&'static str, bool>,
}

/// Whether a gesture on a control is bound.
pub type Bound<'a> = &'a dyn Fn(&str, Gesture) -> bool;

impl Recognizer {
    pub fn new(timing: Timing) -> Recognizer {
        Recognizer {
            timing,
            states: HashMap::new(),
            ignore_release: HashMap::new(),
        }
    }

    pub fn set_timing(&mut self, timing: Timing) {
        self.timing = timing;
    }

    fn state(&self, b: &str) -> State {
        self.states
            .get(b)
            .copied()
            .unwrap_or(State::Up { released: None })
    }

    pub fn button(
        &mut self,
        b: &'static str,
        pressed: bool,
        now: Instant,
        bound: Bound,
    ) -> Vec<(&'static str, Gesture)> {
        let mut out = vec![];
        let st = self.state(b);
        if pressed {
            match st {
                State::Up { released: Some(t) } if now.duration_since(t) < self.timing.debounce => {
                    self.ignore_release.insert(b, true);
                }
                State::Pending { .. } => {
                    self.states.insert(
                        b,
                        State::Down {
                            since: now,
                            second: true,
                            held: false,
                            turned: false,
                        },
                    );
                }
                State::Up { .. } => {
                    self.states.insert(
                        b,
                        State::Down {
                            since: now,
                            second: false,
                            held: false,
                            turned: false,
                        },
                    );
                }
                // Duplicate press: keep the original.
                State::Down { .. } => {}
            }
            return out;
        }
        if self.ignore_release.remove(b).unwrap_or(false) {
            return out;
        }
        let State::Down {
            second,
            held,
            turned,
            ..
        } = st
        else {
            return out;
        };
        let mut next = State::Up {
            released: Some(now),
        };
        if held {
            out.push((b, Gesture::Release));
        } else if turned {
            // Press + turn: the turn steps were the gesture.
        } else if second {
            out.push((b, Gesture::Double));
        } else if bound(b, Gesture::Double) {
            next = State::Pending {
                until: now + self.timing.double_tap,
            };
        } else {
            out.push((b, Gesture::Tap));
        }
        self.states.insert(b, next);
        out
    }

    /// `delta` steps of a turning control (+ clockwise); while that control
    /// is pressed they are press-turns.
    pub fn turn(
        &mut self,
        control: &'static str,
        delta: i32,
        now: Instant,
    ) -> Vec<(&'static str, Gesture)> {
        let _ = now;
        let pressed = matches!(self.state(control), State::Down { held: false, .. });
        if let Some(State::Down { turned, .. }) = self.states.get_mut(control) {
            *turned = true;
        }
        let g = match (pressed, delta > 0) {
            (true, true) => Gesture::PressRight,
            (true, false) => Gesture::PressLeft,
            (false, true) => Gesture::Right,
            (false, false) => Gesture::Left,
        };
        vec![(control, g); delta.unsigned_abs() as usize]
    }

    pub fn tick(&mut self, now: Instant, bound: Bound) -> Vec<(&'static str, Gesture)> {
        let mut out = vec![];
        for (b, st) in self.states.iter_mut() {
            match *st {
                State::Pending { until } if now >= until => {
                    out.push((*b, Gesture::Tap));
                    *st = State::Up { released: None };
                }
                State::Down {
                    since,
                    held: false,
                    turned: false,
                    second,
                    ..
                } if now.duration_since(since) >= self.timing.hold && bound(b, Gesture::Hold) => {
                    out.push((*b, Gesture::Hold));
                    *st = State::Down {
                        since,
                        second,
                        held: true,
                        turned: false,
                    };
                }
                _ => {}
            }
        }
        out.sort();
        out
    }

    /// The caller consumed a press (it was not fed in): ignore its release
    /// and forget any half-finished gesture on this control.
    pub fn swallow(&mut self, b: &'static str) {
        self.states.insert(b, State::Up { released: None });
        self.ignore_release.insert(b, true);
    }

    /// Device gone or handed back: end holds so held shortcuts are released.
    pub fn reset(&mut self) -> Vec<(&'static str, Gesture)> {
        let mut out: Vec<_> = self
            .states
            .iter()
            .filter(|(_, s)| matches!(s, State::Down { held: true, .. }))
            .map(|(b, _)| (*b, Gesture::Release))
            .collect();
        out.sort();
        self.states.clear();
        self.ignore_release.clear();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Gesture::*;

    const KEY1: &str = "key1";
    const KEY2: &str = "key2";
    const KEY3: &str = "key3";
    const KNOB: &str = "knob";

    fn rec() -> (Recognizer, Instant) {
        let t = Timing {
            hold: Duration::from_millis(500),
            double_tap: Duration::from_millis(300),
            debounce: Duration::from_millis(30),
        };
        (Recognizer::new(t), Instant::now())
    }
    fn ms(t0: Instant, n: u64) -> Instant {
        t0 + Duration::from_millis(n)
    }
    const NOTHING: &dyn Fn(&str, Gesture) -> bool = &|_, _| false;
    const ALL: &dyn Fn(&str, Gesture) -> bool = &|_, _| true;

    #[test]
    fn tap_fires_on_release_when_nothing_else_is_bound() {
        let (mut r, t0) = rec();
        assert!(r.button(KEY2, true, t0, NOTHING).is_empty());
        // Even a long press is a tap when hold is unbound.
        assert!(r.tick(ms(t0, 900), NOTHING).is_empty());
        assert_eq!(
            r.button(KEY2, false, ms(t0, 1000), NOTHING),
            vec![(KEY2, Tap)]
        );
    }

    #[test]
    fn double_and_delayed_tap() {
        let (mut r, t0) = rec();
        r.button(KEY1, true, t0, ALL);
        assert!(r.button(KEY1, false, ms(t0, 80), ALL).is_empty());
        r.button(KEY1, true, ms(t0, 200), ALL);
        assert_eq!(
            r.button(KEY1, false, ms(t0, 260), ALL),
            vec![(KEY1, Double)]
        );
        // A single tap fires once the window closes.
        r.button(KEY1, true, ms(t0, 1000), ALL);
        r.button(KEY1, false, ms(t0, 1080), ALL);
        assert!(r.tick(ms(t0, 1300), ALL).is_empty());
        assert_eq!(r.tick(ms(t0, 1380), ALL), vec![(KEY1, Tap)]);
    }

    #[test]
    fn hold_fires_while_down_then_release() {
        let (mut r, t0) = rec();
        r.button(KEY1, true, t0, ALL);
        assert!(r.tick(ms(t0, 499), ALL).is_empty());
        assert_eq!(r.tick(ms(t0, 500), ALL), vec![(KEY1, Hold)]);
        assert!(r.tick(ms(t0, 900), ALL).is_empty());
        assert_eq!(
            r.button(KEY1, false, ms(t0, 2000), ALL),
            vec![(KEY1, Release)]
        );
    }

    #[test]
    fn knob_turns_with_and_without_press() {
        let (mut r, t0) = rec();
        assert_eq!(r.turn(KNOB, 1, t0), vec![(KNOB, Right)]);
        assert_eq!(r.turn(KNOB, -2, t0), vec![(KNOB, Left), (KNOB, Left)]);
        r.button(KNOB, true, ms(t0, 10), ALL);
        assert_eq!(r.turn(KNOB, 1, ms(t0, 100)), vec![(KNOB, PressRight)]);
        // Turning cancels the hold and the tap.
        assert!(r.tick(ms(t0, 900), ALL).is_empty());
        assert!(r.button(KNOB, false, ms(t0, 1000), ALL).is_empty());
    }

    #[test]
    fn turn_gestures_follow_the_named_control() {
        let (mut r, t0) = rec();
        assert_eq!(r.turn("knob", 1, t0), vec![("knob", Right)]);
        // Pressing another control does not make a turn a press-turn.
        r.button("key1", true, ms(t0, 10), ALL);
        assert_eq!(r.turn("knob", 1, ms(t0, 20)), vec![("knob", Right)]);
        r.button("knob", true, ms(t0, 30), ALL);
        assert_eq!(r.turn("knob", 1, ms(t0, 40)), vec![("knob", PressRight)]);
        assert_eq!(r.turn("knob", -1, ms(t0, 50)), vec![("knob", PressLeft)]);
    }

    #[test]
    fn swallowed_press_yields_nothing() {
        let (mut r, t0) = rec();
        r.button(KEY1, true, t0, ALL);
        r.button(KEY1, false, ms(t0, 50), ALL);
        // A press handled elsewhere: not fed in, then swallowed.
        r.swallow(KEY1);
        assert!(r.button(KEY1, false, ms(t0, 150), ALL).is_empty());
        assert!(r.tick(ms(t0, 1000), ALL).is_empty());
        r.button(KEY1, true, ms(t0, 1100), NOTHING);
        assert_eq!(
            r.button(KEY1, false, ms(t0, 1150), NOTHING),
            vec![(KEY1, Tap)]
        );
    }

    #[test]
    fn bounce_is_ignored_and_reset_releases_holds() {
        let (mut r, t0) = rec();
        r.button(KEY3, true, t0, NOTHING);
        assert_eq!(
            r.button(KEY3, false, ms(t0, 50), NOTHING),
            vec![(KEY3, Tap)]
        );
        // Re-press 10 ms after release: bounce.
        assert!(r.button(KEY3, true, ms(t0, 60), NOTHING).is_empty());
        assert!(r.button(KEY3, false, ms(t0, 70), NOTHING).is_empty());
        r.button(KEY1, true, ms(t0, 100), ALL);
        r.tick(ms(t0, 700), ALL);
        assert_eq!(r.reset(), vec![(KEY1, Release)]);
        assert!(r.button(KEY1, false, ms(t0, 800), ALL).is_empty());
    }

    #[test]
    fn reset_releases_held_controls_by_name() {
        let (mut r, t0) = rec();
        r.button("siri", true, t0, ALL);
        assert_eq!(r.tick(ms(t0, 600), ALL), vec![("siri", Hold)]);
        assert!(r.reset().contains(&("siri", Release)));
        // Its release, if it still comes, is not a second one.
        assert!(r.button("siri", false, ms(t0, 900), ALL).is_empty());
    }
}
