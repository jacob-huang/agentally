//! Carries out bound actions on its own thread so typing or a slow command
//! never delays the device loop (heartbeats every 0.8 s).

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use agentally_api::Gesture;
use agentally_config::{keys, Action, Combo, Step};

use crate::keyboard::{Keyboard, OPEN_HINT, PERMISSION_HINT};

pub enum Job {
    Run {
        action: Action,
        /// The control's name (`key1`, `select`).
        control: &'static str,
        gesture: Gesture,
    },
    /// Release whatever `{ hold = … }` holds for this control.
    Release(&'static str),
    /// Type dictated text; characters with no US-layout key are replaced
    /// by a close ASCII equivalent or dropped.
    Type(String),
}

#[derive(Clone)]
pub struct Injector {
    tx: Sender<Job>,
    /// Why key actions cannot run (no /dev/uinput access), if so.
    pub error: Arc<Mutex<Option<String>>>,
}

impl Injector {
    pub fn spawn() -> Injector {
        let (tx, rx) = channel();
        let error = Arc::new(Mutex::new(None));
        let e = error.clone();
        thread::Builder::new()
            .name("actions".into())
            .spawn(move || run(rx, e))
            .expect("spawn actions thread");
        Injector { tx, error }
    }

    pub fn send(&self, job: Job) {
        let _ = self.tx.send(job);
    }
}

/// Wait between attempts to open /dev/uinput.
const RETRY: Duration = Duration::from_secs(5);

struct Worker {
    kb: Option<Keyboard>,
    error: Arc<Mutex<Option<String>>>,
    last_attempt: Option<Instant>,
    held: HashMap<&'static str, Combo>,
}

impl Worker {
    fn keyboard(&mut self) -> Option<&mut Keyboard> {
        if self.kb.is_none() && self.last_attempt.is_none_or(|t| t.elapsed() >= RETRY) {
            self.last_attempt = Some(Instant::now());
            match Keyboard::open(&keys::all_codes()) {
                Ok(k) => {
                    log!("virtual keyboard ready");
                    *self.error.lock().unwrap() = None;
                    self.kb = Some(k);
                }
                Err(e) => {
                    let msg = format!("key actions disabled: {OPEN_HINT} ({e}); {PERMISSION_HINT}");
                    if self.error.lock().unwrap().as_deref() != Some(&msg) {
                        log!("{msg}");
                    }
                    *self.error.lock().unwrap() = Some(msg);
                }
            }
        }
        self.kb.as_mut()
    }

    fn with_kb(&mut self, f: impl FnOnce(&mut Keyboard) -> std::io::Result<()>) {
        if let Some(kb) = self.keyboard() {
            if let Err(e) = f(kb) {
                log!("virtual keyboard write failed: {e}; recreating");
                self.kb = None;
                self.last_attempt = None;
            }
        }
    }

    fn run(&mut self, action: Action, control: &'static str, gesture: Gesture) {
        match action {
            // Voice actions are carried out by the device thread and `voice`.
            Action::None
            | Action::Ack
            | Action::Voice { .. }
            | Action::VoiceToggle { .. }
            | Action::VoiceSubmit
            | Action::VoiceDeliverToggle
            | Action::OrcaNext => {}
            Action::Keys(list) => self.with_kb(|kb| {
                for c in &list {
                    kb.tap(&c.mods, c.key)?;
                }
                Ok(())
            }),
            Action::Text(text) => self.with_kb(|kb| type_text(kb, &text)),
            Action::Macro(steps) => {
                for step in steps {
                    match step {
                        Step::Keys(c) => self.with_kb(|kb| kb.tap(&c.mods, c.key)),
                        Step::Text(t) => self.with_kb(|kb| type_text(kb, &t)),
                        Step::Command(cmd) => spawn_command(&cmd, control, gesture),
                        Step::Wait(d) => thread::sleep(d),
                    }
                }
            }
            Action::Scroll(n) => self.with_kb(|kb| kb.wheel(n)),
            Action::Hold { combo, .. } => {
                let c = combo.clone();
                self.with_kb(|kb| kb.down(&c.mods, c.key));
                self.held.insert(control, combo);
            }
            Action::Command(cmd) => spawn_command(&cmd, control, gesture),
        }
    }

    fn release(&mut self, control: &'static str) {
        if let Some(c) = self.held.remove(&control) {
            self.with_kb(|kb| kb.up(&c.mods, c.key));
        }
    }
}

fn type_text(kb: &mut Keyboard, text: &str) -> std::io::Result<()> {
    for ch in text.chars() {
        if let Some((key, shift)) = keys::char_key(ch) {
            let mods: &[u16] = if shift { &[keys::KEY_LEFTSHIFT] } else { &[] };
            kb.tap(mods, key)?;
        }
    }
    Ok(())
}

fn spawn_command(cmd: &str, control: &str, gesture: Gesture) {
    let spawned = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .env("AGENTALLY_CONTROL", control)
        .env("AGENTALLY_GESTURE", gesture.name())
        // The names before 0.3.0, for commands written then.
        .env("VIBEKEY_CONTROL", control)
        .env("VIBEKEY_GESTURE", gesture.name())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        // Reap it in the background so it never becomes a zombie.
        Ok(mut child) => {
            thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => log!("command {cmd:?} failed to start: {e}"),
    }
}

/// Map typographic characters whisper likes to plain ASCII; drop what the
/// virtual keyboard cannot type. Returns the text and how many were dropped.
pub fn typeable(text: &str) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut dropped = 0;
    for c in text.chars() {
        let mapped: &str = match c {
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{2032}' => "'",
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{2033}' => "\"",
            '\u{2013}' | '\u{2014}' | '\u{2212}' => "-",
            '\u{2026}' => "...",
            '\u{00A0}' | '\u{2009}' | '\u{202F}' | '\t' | '\n' | '\r' => " ",
            _ => {
                if keys::char_key(c).is_some() {
                    out.push(c);
                } else {
                    dropped += 1;
                }
                continue;
            }
        };
        out.push_str(mapped);
    }
    (out, dropped)
}

fn run(rx: Receiver<Job>, error: Arc<Mutex<Option<String>>>) {
    let mut w = Worker {
        kb: None,
        error,
        last_attempt: None,
        held: HashMap::new(),
    };
    // Open early so the first key press is not delayed by device creation.
    w.keyboard();
    loop {
        // After a reboot the daemon can start before logind grants the session
        // access to /dev/uinput, so keep trying without waiting for a key.
        let job = if w.kb.is_some() {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            rx.recv_timeout(RETRY)
        };
        let job = match job {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => {
                w.keyboard();
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match job {
            Job::Run {
                action,
                control,
                gesture,
            } => w.run(action, control, gesture),
            Job::Release(control) => w.release(control),
            Job::Type(text) => {
                let (text, dropped) = typeable(&text);
                if dropped > 0 {
                    log!("voice: {dropped} characters have no key on the US layout and were left out");
                }
                w.with_kb(|kb| {
                    for ch in text.chars() {
                        if let Some((key, shift)) = keys::char_key(ch) {
                            let mods: &[u16] = if shift { &[keys::KEY_LEFTSHIFT] } else { &[] };
                            kb.type_key(mods, key)?;
                        }
                    }
                    Ok(())
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::typeable;

    #[test]
    fn typeable_maps_and_drops() {
        assert_eq!(
            typeable("It\u{2019}s \u{201C}fine\u{201D}\u{2026}"),
            ("It's \"fine\"...".into(), 0)
        );
        assert_eq!(typeable("caf\u{e9} \u{2014} ok"), ("caf - ok".into(), 1));
        assert_eq!(typeable("a\nb"), ("a b".into(), 0));
    }
}
