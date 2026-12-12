//! Steps of `agentally fix-lights`, for a key unit whose lights stay dark while
//! it acknowledges every lighting write (docs/PROTOCOL.md, "Stuck lights").
//! The client names a step; this module turns it into a fixed list of frames
//! and records what the device sends back meanwhile. Nothing here can send a
//! frame a client chose.

use std::collections::VecDeque;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use agentally_api::RepairStep;
use agentally_proto::{settings, status};

use crate::engine::{Action, Engine};

/// Reboot `01 01 0c 00` (vibekey-elements' "Soft reboot AU05 hardware").
pub const REBOOT: [u8; 4] = [0x01, 0x01, 0x0C, 0x00];

/// The read-only queries of the healthy baseline
/// (`fixtures/2026-12-10-lights-healthy-queries.txt`): byte 3 is `01` (get)
/// on every one.
pub const QUERIES: [[u8; 4]; 17] = [
    [0x06, 0x03, 0x0A, 0x01],
    [0x01, 0x04, 0x04, 0x01],
    [0x01, 0x01, 0x02, 0x01],
    [0x01, 0x0B, 0x89, 0x01],
    [0x01, 0x0B, 0x88, 0x01],
    [0x01, 0x01, 0x90, 0x01],
    [0x01, 0x01, 0x0D, 0x01],
    [0x01, 0x01, 0x2C, 0x01],
    [0x01, 0x01, 0x42, 0x01],
    [0x01, 0x01, 0x2A, 0x01],
    [0x01, 0x01, 0x34, 0x01],
    [0x01, 0x06, 0x20, 0x01],
    [0x01, 0x06, 0x21, 0x01],
    [0x01, 0x06, 0x31, 0x01],
    [0x01, 0x06, 0x37, 0x01],
    [0x01, 0x06, 0x39, 0x01],
    [0x01, 0x06, 0x11, 0x01],
];

const QUERY_SPACING: Duration = Duration::from_millis(250);
/// How long a changed setting stays before it is put back.
const HOLD: Duration = Duration::from_millis(1500);
/// Time for the replies (and the relight) after the last frame.
const TAIL: Duration = Duration::from_millis(1500);
/// A restarting key unit needs a few seconds to come back online.
const REBOOT_WATCH: Duration = Duration::from_secs(12);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Op {
    Send(Vec<u8>),
    /// Have the engine write every lit LED's effect again.
    Relight,
}

pub type Reply = Result<Vec<String>, String>;

pub struct Run {
    step: RepairStep,
    start: Instant,
    ops: VecDeque<(Duration, Op)>,
    end: Duration,
    frames: Vec<String>,
    reply: Sender<Reply>,
}

impl Run {
    /// `Err` if the step cannot run now (no lighting record read yet).
    pub fn start(
        step: RepairStep,
        engine: &Engine,
        now: Instant,
        reply: Sender<Reply>,
    ) -> Result<Run, (String, Sender<Reply>)> {
        let ops = match plan(step, engine) {
            Ok(ops) => ops,
            Err(e) => return Err((e, reply)),
        };
        let end = ops.last().map_or(Duration::ZERO, |(t, _)| *t)
            + if step == RepairStep::Reboot {
                REBOOT_WATCH
            } else {
                TAIL
            };
        Ok(Run {
            step,
            start: now,
            ops: ops.into(),
            end,
            frames: vec![],
            reply,
        })
    }

    pub fn step(&self) -> RepairStep {
        self.step
    }

    /// A frame from the device while the step runs.
    pub fn record(&mut self, frame: &[u8], now: Instant) {
        if frame.starts_with(&status::HEARTBEAT) {
            return;
        }
        let t = now.duration_since(self.start).as_millis();
        self.frames.push(format!("+{t:5} < {}", hex(trim(frame))));
    }

    /// Actions due now; `true` once the step is over.
    pub fn poll(&mut self, engine: &mut Engine, now: Instant) -> (Vec<Action>, bool) {
        let at = now.duration_since(self.start);
        let mut out = vec![];
        while self.ops.front().is_some_and(|(t, _)| *t <= at) {
            let (_, op) = self.ops.pop_front().unwrap();
            let t = at.as_millis();
            match op {
                Op::Send(f) => {
                    self.frames.push(format!("+{t:5} > {}", hex(&f)));
                    out.push(Action::Send(f));
                }
                Op::Relight => {
                    self.frames.push(format!("+{t:5} relight"));
                    engine.relight_now(now);
                }
            }
        }
        (out, self.ops.is_empty() && at >= self.end)
    }

    pub fn finish(self) {
        let _ = self.reply.send(Ok(self.frames));
    }

    pub fn abort(self, why: &str) {
        let _ = self.reply.send(Err(why.to_owned()));
    }
}

fn plan(step: RepairStep, engine: &Engine) -> Result<Vec<(Duration, Op)>, String> {
    let ms = |n: u64| Duration::from_millis(n);
    let hold = HOLD.as_millis() as u64;
    Ok(match step {
        RepairStep::Snapshot => QUERIES
            .iter()
            .enumerate()
            .map(|(i, q)| (QUERY_SPACING * i as u32, Op::Send(q.to_vec())))
            .collect(),
        RepairStep::Rewrite => vec![(ms(0), Op::Relight)],
        RepairStep::ModeCycle => {
            let rec = engine
                .lighting()
                .ok_or("the lighting record has not been read yet")?;
            let mut off = rec.clone();
            off.mode = 0;
            vec![
                (
                    ms(0),
                    Op::Send(settings::lighting_write_frame(&off, 0x01, 0)),
                ),
                (
                    ms(hold),
                    Op::Send(settings::lighting_write_frame(rec, 0x01, 0)),
                ),
                (ms(hold + 500), Op::Relight),
            ]
        }
        RepairStep::OnlineCycle => vec![
            (ms(0), Op::Send(status::software_online(false).to_vec())),
            (ms(hold), Op::Send(status::software_online(true).to_vec())),
            (ms(hold + 500), Op::Relight),
        ],
        RepairStep::Reboot => vec![(ms(0), Op::Send(REBOOT.to_vec()))],
    })
}

/// Trailing zero padding removed, at least 4 bytes kept.
fn trim(f: &[u8]) -> &[u8] {
    let n = f.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    &f[..n.max(4).min(f.len())]
}

fn hex(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Config;
    use std::sync::mpsc::channel;

    fn engine_with_record() -> Engine {
        let t = Instant::now();
        let mut e = Engine::new(Config::default(), t, None);
        let mut f = vec![0x81, 0x0B, 0x88, 0x11, 0, 0, 2, 7];
        for _ in 0..4 {
            f.extend_from_slice(&[1, 10, 2, 7, 7]);
        }
        e.on_frame(&f, t);
        e
    }

    fn sends(a: &[Action]) -> Vec<Vec<u8>> {
        a.iter()
            .filter_map(|a| {
                if let Action::Send(f) = a {
                    Some(f.clone())
                } else {
                    None
                }
            })
            .collect()
    }

    #[test]
    fn snapshot_sends_only_gets() {
        for q in QUERIES {
            assert_eq!(q[3], 0x01, "{q:02x?} is not a get");
        }
        let e = engine_with_record();
        let ops = plan(RepairStep::Snapshot, &e).unwrap();
        assert_eq!(ops.len(), QUERIES.len());
    }

    #[test]
    fn mode_cycle_turns_lighting_off_and_restores_the_record() {
        let mut e = engine_with_record();
        let (tx, rx) = channel();
        let t0 = Instant::now();
        let mut run = Run::start(RepairStep::ModeCycle, &e, t0, tx).unwrap_or_else(|_| panic!());
        let (a, done) = run.poll(&mut e, t0);
        assert!(!done);
        let first = sends(&a);
        assert_eq!(first.len(), 1);
        assert_eq!(
            &first[0][..8],
            &[0x01, 0x0B, 0x88, 0x04, 0x01, 0x00, 0x00, 7]
        );
        let (a, _) = run.poll(&mut e, t0 + HOLD);
        assert_eq!(
            &sends(&a)[0][..8],
            &[0x01, 0x0B, 0x88, 0x04, 0x01, 0x00, 0x02, 7]
        );
        run.record(&[0x81, 0x0B, 0x88, 0x14, 0, 0, 0], t0 + HOLD);
        run.record(&status::HEARTBEAT, t0 + HOLD);
        let (_, done) = run.poll(&mut e, t0 + HOLD + Duration::from_secs(5));
        assert!(done);
        run.finish();
        let frames = rx.recv().unwrap().unwrap();
        assert_eq!(frames.iter().filter(|l| l.contains(" > ")).count(), 2);
        assert_eq!(
            frames.iter().filter(|l| l.contains(" < ")).count(),
            1,
            "heartbeat echoes are left out"
        );
        assert!(frames.iter().any(|l| l.ends_with("relight")));
    }

    #[test]
    fn mode_cycle_needs_the_record() {
        let e = Engine::new(Config::default(), Instant::now(), None);
        let (tx, _rx) = channel();
        assert!(Run::start(RepairStep::ModeCycle, &e, Instant::now(), tx).is_err());
    }

    #[test]
    fn reboot_sends_the_reboot_frame_and_watches_longer() {
        let mut e = engine_with_record();
        let (tx, _rx) = channel();
        let t0 = Instant::now();
        let mut run = Run::start(RepairStep::Reboot, &e, t0, tx).unwrap_or_else(|_| panic!());
        assert_eq!(sends(&run.poll(&mut e, t0).0), vec![REBOOT.to_vec()]);
        assert!(!run.poll(&mut e, t0 + Duration::from_secs(5)).1);
        assert!(run.poll(&mut e, t0 + REBOOT_WATCH).1);
    }

    #[test]
    fn trims_padding() {
        assert_eq!(hex(trim(&[0x81, 0x01, 0x0D, 0x11, 0, 0, 0])), "81 01 0d 11");
        assert_eq!(
            hex(trim(&[0x06, 0x03, 0x0A, 0x11, 0x01, 0, 0])),
            "06 03 0a 11 01"
        );
    }
}
