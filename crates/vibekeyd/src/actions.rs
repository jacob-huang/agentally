//! Carries out bound actions on its own thread so typing or a slow command
//! never delays the device loop (heartbeats every 0.8 s).

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use vibekey_api::{Button, Gesture};
use vibekey_config::{keys, Action, Combo};

use crate::uinput::Keyboard;

pub enum Job {
    Run { action: Action, control: Button, gesture: Gesture },
    /// Release whatever `{ hold = … }` holds for this control.
    Release(Button),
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

struct Worker {
    kb: Option<Keyboard>,
    error: Arc<Mutex<Option<String>>>,
    last_attempt: Option<Instant>,
    held: HashMap<Button, Combo>,
}

impl Worker {
    fn keyboard(&mut self) -> Option<&mut Keyboard> {
        if self.kb.is_none() && self.last_attempt.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
            self.last_attempt = Some(Instant::now());
            match Keyboard::open(&keys::all_codes()) {
                Ok(k) => {
                    eprintln!("virtual keyboard ready");
                    *self.error.lock().unwrap() = None;
                    self.kb = Some(k);
                }
                Err(e) => {
                    let msg = format!(
                        "key actions disabled: cannot open /dev/uinput ({e}); install packaging/linux/70-vibekey.rules"
                    );
                    if self.error.lock().unwrap().as_deref() != Some(&msg) {
                        eprintln!("{msg}");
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
                eprintln!("virtual keyboard write failed: {e}; recreating");
                self.kb = None;
                self.last_attempt = None;
            }
        }
    }

    fn run(&mut self, action: Action, control: Button, gesture: Gesture) {
        match action {
            Action::None | Action::Ack => {}
            Action::Keys(list) => self.with_kb(|kb| {
                for c in &list {
                    kb.tap(&c.mods, c.key)?;
                }
                Ok(())
            }),
            Action::Text(text) => self.with_kb(|kb| {
                for ch in text.chars() {
                    if let Some((key, shift)) = keys::char_key(ch) {
                        let mods: &[u16] = if shift { &[keys::KEY_LEFTSHIFT] } else { &[] };
                        kb.tap(mods, key)?;
                    }
                }
                Ok(())
            }),
            Action::Scroll(n) => self.with_kb(|kb| kb.wheel(n)),
            Action::Hold { combo, .. } => {
                let c = combo.clone();
                self.with_kb(|kb| kb.down(&c.mods, c.key));
                self.held.insert(control, combo);
            }
            Action::Command(cmd) => {
                let spawned = Command::new("sh")
                    .arg("-c")
                    .arg(&cmd)
                    .env("VIBEKEY_CONTROL", control.name())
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
                    Err(e) => eprintln!("command {cmd:?} failed to start: {e}"),
                }
            }
        }
    }

    fn release(&mut self, control: Button) {
        if let Some(c) = self.held.remove(&control) {
            self.with_kb(|kb| kb.up(&c.mods, c.key));
        }
    }
}

fn run(rx: Receiver<Job>, error: Arc<Mutex<Option<String>>>) {
    let mut w = Worker { kb: None, error, last_attempt: None, held: HashMap::new() };
    // Open early so the first key press is not delayed by device creation.
    w.keyboard();
    for job in rx {
        match job {
            Job::Run { action, control, gesture } => w.run(action, control, gesture),
            Job::Release(control) => w.release(control),
        }
    }
}
