//! `agentally device`: read the settings stored on the keypad and change one.
//!
//! A job reads every setting, writes the change if the keypad does not have
//! it already, then reads everything again and checks the change took. The
//! writes are fixed commands built here from a [`DeviceChange`]; nothing here
//! can send a frame a client chose. Lighting changes go through the engine,
//! which owns the lighting record.

use std::time::{Duration, Instant};

use agentally_api::{DeviceChange, DeviceSettings};
use agentally_proto::settings;

use crate::engine::{Action, Engine};

/// The reads, in order. The lighting reply also reaches the engine, which
/// takes it as its periodic re-read.
const READS: [[u8; 4]; 4] = [
    settings::NOISE_REDUCTION_REQUEST,
    settings::STANDBY_DELAY_REQUEST,
    settings::SLEEP_DELAY_REQUEST,
    settings::LIGHTING_REQUEST,
];
const READ_SPACING: Duration = Duration::from_millis(100);
/// From the first read until the replies count as missing.
const READ_WAIT: Duration = Duration::from_millis(2500);
/// From a write until the read-back starts.
const SETTLE: Duration = Duration::from_millis(400);
/// Ulanzi Studio's noise-reduction parameters (low, high), sent with "on".
const NOISE_ON_PARAMS: (u16, u16) = settings::NOISE_REDUCTION_STUDIO_PARAMS;

pub type Reply = Result<(DeviceSettings, bool), String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Reading; then write if there is a change to make.
    Before,
    /// Reading back after the write.
    After,
}

pub struct Job {
    change: Option<DeviceChange>,
    phase: Phase,
    /// When the current phase's reads go out (the first at this time).
    reads_at: Instant,
    sent: usize,
    got: DeviceSettings,
    /// Noise-reduction parameters as read, kept when turning it off.
    noise_params: Option<(u16, u16)>,
    reply: std::sync::mpsc::Sender<Reply>,
}

impl Job {
    pub fn start(
        change: Option<DeviceChange>,
        engine: &Engine,
        now: Instant,
        reply: std::sync::mpsc::Sender<Reply>,
    ) -> Result<Job, (String, std::sync::mpsc::Sender<Reply>)> {
        if let Some(c) = change {
            if let Err(e) = c.check() {
                return Err((e, reply));
            }
            if !engine.writes_allowed() {
                return Err((
                    format!(
                        "key unit firmware {} is untested (tested: {}); set device.untested_firmware = true to change its settings",
                        engine.key_unit_firmware().unwrap_or("not read yet"),
                        agentally_api::TESTED_FIRMWARE.join(", ")
                    ),
                    reply,
                ));
            }
        }
        Ok(Job {
            change,
            phase: Phase::Before,
            reads_at: now,
            sent: 0,
            got: DeviceSettings::default(),
            noise_params: None,
            reply,
        })
    }

    /// A frame from the device while the job runs.
    pub fn record(&mut self, f: &[u8]) {
        let g = &mut self.got;
        if settings::is_noise_reduction_reply(f) {
            if let Ok(n) = settings::parse_noise_reduction_setting(f) {
                g.noise_reduction = Some(n.level != 0);
                self.noise_params = Some((n.low, n.high));
            }
        } else if settings::is_standby_delay_reply(f) {
            g.standby_delay = settings::parse_u32_reply(f).ok();
        } else if settings::is_sleep_delay_reply(f) {
            g.sleep_delay = settings::parse_u32_reply(f).ok();
        } else if settings::is_lighting_reply(f) {
            if let Ok(l) = settings::parse_lighting(f) {
                g.lights_mode = Some(l.mode);
                g.brightness = Some(l.brightness);
                g.solid_brightness = Some(l.lights.map(|x| x.always_on_brightness));
                g.breathing_brightness = Some(l.lights.map(|x| x.breathe_brightness));
                g.breathing_level = Some(l.lights.map(|x| x.breathe_level));
            }
        }
    }

    fn complete(&self) -> bool {
        let g = &self.got;
        g.noise_reduction.is_some()
            && g.standby_delay.is_some()
            && g.sleep_delay.is_some()
            && g.lights_mode.is_some()
    }

    /// Frames due now, and the reply once the job is over.
    pub fn poll(&mut self, engine: &mut Engine, now: Instant) -> (Vec<Action>, Option<Reply>) {
        let mut out = vec![];
        while self.sent < READS.len() && now >= self.reads_at + READ_SPACING * self.sent as u32 {
            out.push(Action::Send(READS[self.sent].to_vec()));
            self.sent += 1;
        }
        let read_done =
            self.sent == READS.len() && (self.complete() || now >= self.reads_at + READ_WAIT);
        if !read_done {
            return (out, None);
        }
        match (self.phase, self.change) {
            (Phase::Before, Some(c)) => match self.writes(c, engine, now) {
                Ok(w) if w.is_empty() => (out, Some(Ok((self.got.clone(), false)))),
                Ok(w) => {
                    out.extend(w.into_iter().map(Action::Send));
                    self.phase = Phase::After;
                    self.reads_at = now + SETTLE;
                    self.sent = 0;
                    self.got = DeviceSettings::default();
                    (out, None)
                }
                Err(e) => (out, Some(Err(e))),
            },
            (Phase::After, Some(c)) => {
                let r = match self.got.shows(c) {
                    Some(true) => Ok((self.got.clone(), true)),
                    Some(false) => Err(format!(
                        "the keypad took the write but reads back {:?}",
                        self.got
                    )),
                    None => Err("the keypad did not answer the read-back".into()),
                };
                (out, Some(r))
            }
            (_, None) => (out, Some(Ok((self.got.clone(), false)))),
        }
    }

    /// The writes for `c`, none if the keypad already has it.
    fn writes(
        &self,
        c: DeviceChange,
        engine: &mut Engine,
        now: Instant,
    ) -> Result<Vec<Vec<u8>>, String> {
        match self.got.shows(c) {
            Some(true) => return Ok(vec![]),
            Some(false) => {}
            None => return Err("the keypad did not answer the first read".into()),
        }
        Ok(match c {
            DeviceChange::NoiseReduction(on) => {
                let (low, high) = if on {
                    NOISE_ON_PARAMS
                } else {
                    self.noise_params.unwrap_or(NOISE_ON_PARAMS)
                };
                vec![settings::noise_reduction_write(u8::from(on), low, high).to_vec()]
            }
            DeviceChange::StandbyDelay(s) => vec![settings::standby_delay_write(s).to_vec()],
            DeviceChange::SleepDelay(s) => vec![settings::sleep_delay_write(s).to_vec()],
            DeviceChange::LightsMode(m) => engine.change_lighting(|l| l.mode = m.byte(), now)?,
            DeviceChange::Brightness(b) => engine.change_lighting(
                |l| {
                    l.brightness = b;
                    for x in &mut l.lights {
                        x.always_on_brightness = b;
                        x.breathe_brightness = b;
                    }
                },
                now,
            )?,
        })
    }

    pub fn finish(self, r: Reply) {
        let _ = self.reply.send(r);
    }

    pub fn change(&self) -> Option<DeviceChange> {
        self.change
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Config;
    use std::sync::mpsc::channel;

    fn sends(a: &[Action]) -> Vec<Vec<u8>> {
        a.iter()
            .filter_map(|a| match a {
                Action::Send(f) => Some(f.clone()),
                _ => None,
            })
            .collect()
    }

    fn lighting_reply(mode: u8, b: u8) -> Vec<u8> {
        let mut f = vec![0x81, 0x0B, 0x88, 0x11, 0, 0, mode, b];
        for _ in 0..4 {
            f.extend_from_slice(&[1, 10, 2, b, b]);
        }
        f
    }

    /// A tested key unit with a lighting record, as the device loop has it.
    fn engine() -> Engine {
        let t = Instant::now();
        let mut e = Engine::new(Config::default(), t, None);
        e.on_frame(&[0x81, 4, 4, 0x11, 0x41, 0, 0, 0x28, 0x28, 1, 4, 6, 3], t);
        e.on_frame(&lighting_reply(2, 7), t);
        e
    }

    fn answer(j: &mut Job, nr: u8, standby: u32, sleep: u32, mode: u8, b: u8) {
        j.record(&[0x81, 1, 0x90, 0x11, nr, 0x64, 0, 0x64, 0]);
        let s = standby.to_le_bytes();
        j.record(&[0x81, 1, 0x2C, 0x11, s[0], s[1], s[2], s[3]]);
        let s = sleep.to_le_bytes();
        j.record(&[0x81, 1, 0x42, 0x11, s[0], s[1], s[2], s[3]]);
        j.record(&lighting_reply(mode, b));
    }

    #[test]
    fn read_only_sends_only_gets() {
        let mut e = engine();
        let (tx, _rx) = channel();
        let t = Instant::now();
        let mut j = Job::start(None, &e, t, tx).unwrap_or_else(|_| panic!());
        let (a, r) = j.poll(&mut e, t + Duration::from_secs(1));
        let s = sends(&a);
        assert_eq!(s.len(), 4);
        assert!(s.iter().all(|f| f[3] == 0x01), "{s:02x?}");
        assert!(r.is_none());
        answer(&mut j, 0, 300, 3600, 2, 7);
        let (_, r) = j.poll(&mut e, t + Duration::from_secs(1));
        let (got, changed) = r.unwrap().unwrap();
        assert!(!changed);
        assert_eq!(got.noise_reduction, Some(false));
        assert_eq!(got.standby_delay, Some(300));
        assert_eq!(got.sleep_delay, Some(3600));
        assert_eq!(got.solid_brightness, Some([7; 4]));
    }

    #[test]
    fn sleep_delay_writes_then_reads_back() {
        let mut e = engine();
        let (tx, _rx) = channel();
        let t = Instant::now();
        let mut j = Job::start(Some(DeviceChange::SleepDelay(7200)), &e, t, tx)
            .unwrap_or_else(|_| panic!());
        j.poll(&mut e, t + Duration::from_secs(1));
        answer(&mut j, 0, 300, 3600, 2, 7);
        let t1 = t + Duration::from_secs(1);
        let (a, r) = j.poll(&mut e, t1);
        assert!(r.is_none());
        assert_eq!(sends(&a), vec![vec![1, 1, 0x42, 2, 0x20, 0x1C, 0, 0]]);
        // Read-back after the settle time.
        let (a, _) = j.poll(&mut e, t1 + SETTLE + Duration::from_secs(1));
        assert_eq!(sends(&a).len(), 4);
        answer(&mut j, 0, 300, 7200, 2, 7);
        let (_, r) = j.poll(&mut e, t1 + SETTLE + Duration::from_secs(1));
        assert!(r.unwrap().unwrap().1);
    }

    #[test]
    fn a_value_the_keypad_has_is_not_written() {
        let mut e = engine();
        let (tx, _rx) = channel();
        let t = Instant::now();
        let mut j = Job::start(Some(DeviceChange::NoiseReduction(false)), &e, t, tx)
            .unwrap_or_else(|_| panic!());
        j.poll(&mut e, t + Duration::from_secs(1));
        answer(&mut j, 0, 300, 3600, 2, 7);
        let (a, r) = j.poll(&mut e, t + Duration::from_secs(1));
        assert!(sends(&a).is_empty());
        assert!(!r.unwrap().unwrap().1);
    }

    #[test]
    fn noise_reduction_off_keeps_the_parameters_read() {
        let mut e = engine();
        let (tx, _rx) = channel();
        let t = Instant::now();
        let mut j = Job::start(Some(DeviceChange::NoiseReduction(false)), &e, t, tx)
            .unwrap_or_else(|_| panic!());
        j.poll(&mut e, t + Duration::from_secs(1));
        j.record(&[0x81, 1, 0x90, 0x11, 1, 0x40, 0x06, 0xE8, 0x03]);
        answer_rest(&mut j);
        let (a, _) = j.poll(&mut e, t + Duration::from_secs(1));
        assert_eq!(
            sends(&a),
            vec![vec![1, 1, 0x90, 4, 0, 0x40, 0x06, 0xE8, 0x03]]
        );
    }

    fn answer_rest(j: &mut Job) {
        j.record(&[0x81, 1, 0x2C, 0x11, 0x2C, 1, 0, 0]);
        j.record(&[0x81, 1, 0x42, 0x11, 0x10, 0x0E, 0, 0]);
        j.record(&lighting_reply(2, 7));
    }

    #[test]
    fn brightness_goes_through_the_engine_record() {
        let mut e = engine();
        let (tx, _rx) = channel();
        let t = Instant::now();
        let mut j =
            Job::start(Some(DeviceChange::Brightness(12)), &e, t, tx).unwrap_or_else(|_| panic!());
        j.poll(&mut e, t + Duration::from_secs(1));
        answer(&mut j, 0, 300, 3600, 2, 7);
        let (a, _) = j.poll(&mut e, t + Duration::from_secs(1));
        // Overall brightness, then solid and breathing for each of 4 LEDs.
        assert_eq!(sends(&a).len(), 9);
        let rec = e.lighting().unwrap();
        assert_eq!(rec.brightness, 12);
        assert!(rec
            .lights
            .iter()
            .all(|l| l.always_on_brightness == 12 && l.breathe_brightness == 12));
    }

    #[test]
    fn a_missing_read_back_is_an_error() {
        let mut e = engine();
        let (tx, _rx) = channel();
        let t = Instant::now();
        let mut j = Job::start(Some(DeviceChange::StandbyDelay(600)), &e, t, tx)
            .unwrap_or_else(|_| panic!());
        j.poll(&mut e, t + Duration::from_secs(1));
        answer(&mut j, 0, 300, 3600, 2, 7);
        let t1 = t + Duration::from_secs(1);
        j.poll(&mut e, t1);
        j.poll(&mut e, t1 + SETTLE + Duration::from_secs(1));
        let (_, r) = j.poll(&mut e, t1 + SETTLE + Duration::from_secs(5));
        assert!(r.unwrap().is_err());
    }

    #[test]
    fn out_of_range_values_are_refused() {
        let e = engine();
        let (tx, _rx) = channel();
        let t = Instant::now();
        for c in [
            DeviceChange::Brightness(21),
            DeviceChange::StandbyDelay(5),
            DeviceChange::SleepDelay(30),
        ] {
            assert!(Job::start(Some(c), &e, t, tx.clone()).is_err(), "{c:?}");
        }
    }
}
