//! Device thread: drives the active device through its [`Driver`] (the
//! AU05's is in `au05.rs`); turns its inputs into gestures and bound
//! actions; applies the config and reloads it on change. Reconnects on
//! unplug.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

use agentally_api::devices::{self, DeviceKind};
use agentally_api::{
    AgentState, Battery, Button, DeviceInfo, Event, Gesture, KnownDevice, Status, VoiceState,
};
use agentally_config::{Action as Bound, DeliverMode};

use crate::actions::{Injector, Job};
use crate::driver::{driver_for, has_driver, probe_for, Driver, Input};
use crate::engine::Config;
use crate::gesture::{Recognizer, Timing};
use crate::hub::{DeviceRequest, Hub};
use crate::selection::{self, Choice, Remembered};
use crate::sessions::Timeouts;
use crate::voice::Voice;

const RETRY: Duration = Duration::from_secs(1);
const STATUS_EVERY: Duration = Duration::from_millis(500);
const CONFIG_CHECK_EVERY: Duration = Duration::from_secs(1);
/// How often a device that is not set up is asked whether it is there:
/// nothing chooses it automatically, and the menus' "Set up" item does not
/// depend on it, so a probe (a Bluetooth or HID scan) need not run twice a
/// second.
const PROBE_NOT_SET_UP_EVERY: Duration = Duration::from_secs(5);
/// How long a `device.setup` waits for the device's first press at most:
/// a setup whose `agentally device setup` never ended (killed, a lost
/// terminal) must not keep its device from being forgotten as unpaired.
const SETUP_EXPIRES: Duration = Duration::from_secs(180);

/// Where the config lives and what the command line overrides.
pub struct Settings {
    pub config_path: Option<PathBuf>,
    /// `--idle-handoff` given on the command line wins over the config.
    pub idle_handoff_override: Option<Option<Duration>>,
}

/// Voice input as the device thread sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Mic {
    Idle,
    /// Capture started at key-down; the gesture is not known yet.
    Primed {
        control: &'static str,
        since: Instant,
    },
    /// `deliver`: the binding's own delivery, if it names one.
    Recording {
        control: &'static str,
        hands_free: bool,
        since: Instant,
        deliver: Option<DeliverMode>,
    },
}

/// Turns the active device's inputs into gestures and actions, and owns
/// config reloads.
struct Controls {
    /// The active device: its layout binds the gestures.
    device: &'static DeviceKind,
    rec: Recognizer,
    injector: Injector,
    voice: Voice,
    mic: Mic,
    /// Session id showing the listening LEDs for the current recording.
    voice_id: String,
    voice_seq: u64,
    /// Desktop notification to replace on the next one (GNOME otherwise
    /// queues a new popup until the previous one expires).
    notify_id: Arc<Mutex<Option<u32>>>,
    settings: Settings,
    config_stamp: Option<(SystemTime, u64)>,
    config_error: Option<String>,
    last_config_check: Instant,
}

impl Controls {
    fn new(hub: &Arc<Hub>, device: &'static DeviceKind, settings: Settings) -> Controls {
        let injector = Injector::spawn();
        Controls {
            device,
            rec: Recognizer::new(timing(&hub.config())),
            voice: Voice::spawn(hub.clone(), injector.clone()),
            injector,
            mic: Mic::Idle,
            voice_id: String::new(),
            voice_seq: 0,
            notify_id: Arc::default(),
            settings,
            config_stamp: None,
            config_error: None,
            last_config_check: Instant::now(),
        }
    }

    fn apply(&mut self, hub: &Hub, driver: Option<&mut DynDriver>) {
        let c = hub.config();
        self.rec.set_timing(timing(&c));
        hub.registry.lock().unwrap().set_timeouts(Timeouts {
            working_stale: c.sessions.working_stale,
            done_decay: c.sessions.done_decay,
            forget: c.sessions.forget,
            select: c.orca.select,
        });
        if let Some(d) = driver {
            d.configure(&c, &self.settings);
        }
    }

    fn stamp(&self) -> Option<(SystemTime, u64)> {
        let m = std::fs::metadata(self.settings.config_path.as_ref()?).ok()?;
        Some((m.modified().ok()?, m.len()))
    }

    fn reload_if_changed(&mut self, hub: &Hub, driver: Option<&mut DynDriver>, now: Instant) {
        if now.duration_since(self.last_config_check) < CONFIG_CHECK_EVERY {
            return;
        }
        self.last_config_check = now;
        let stamp = self.stamp();
        if stamp == self.config_stamp {
            return;
        }
        self.config_stamp = stamp;
        let Some(path) = self.settings.config_path.clone() else {
            return;
        };
        match agentally_config::Config::load(&path) {
            Ok(c) => {
                hub.set_config(c);
                self.apply(hub, driver);
                self.config_error = None;
                if stamp.is_some() {
                    log!("config loaded from {}", path.display());
                } else {
                    log!("no config at {}: using built-in defaults", path.display());
                }
            }
            Err(e) => {
                log!("config not applied, keeping the previous one: {e}");
                self.config_error = Some(e);
            }
        }
        // The menus show a config error; they read status again on this.
        hub.publish(Event::Config {
            error: self.config_error.clone(),
        });
    }

    /// Feed one input of the active device through the recognizer and act
    /// on gestures. Publishes the device-neutral `control` and
    /// `control_turn` events; the AU05's own `button` and `knob` events come
    /// from its engine.
    fn on_input(&mut self, hub: &Hub, input: Input, now: Instant) {
        let cfg = hub.config();
        let device = self.device.id;
        let layout = cfg.layout(device);
        let bound = |c: &str, g: Gesture| layout.is_bound(c, g);
        let gestures = match input {
            Input::Press(c) | Input::Release(c) => {
                let pressed = matches!(input, Input::Press(_));
                if pressed && cfg.sessions.ack_on_any_key {
                    // Touching the device counts as having seen finished turns.
                    if hub.registry.lock().unwrap().acknowledge() {
                        log!("key press: finished turns acknowledged");
                    }
                }
                hub.publish(Event::Control {
                    device: device.into(),
                    control: c.into(),
                    pressed,
                });
                if pressed && self.mic_press(hub, &cfg, c, now) {
                    return;
                }
                self.rec.button(c, pressed, now, &bound)
            }
            Input::Turn(c, delta) => {
                hub.publish(Event::ControlTurn {
                    device: device.into(),
                    control: c.into(),
                    delta,
                });
                self.rec.turn(c, delta, now)
            }
            Input::Lost => {
                self.reset(hub);
                return;
            }
        };
        for (c, g) in gestures {
            self.on_gesture(hub, c, g);
        }
    }

    fn tick(&mut self, hub: &Hub, now: Instant) {
        let cfg = hub.config();
        match self.mic {
            // A tap that never became a voice gesture and was not resolved.
            Mic::Primed { since, .. }
                if now.duration_since(since)
                    > cfg.gestures.hold + cfg.gestures.double_tap * 2 + Duration::from_secs(2) =>
            {
                self.voice.discard();
                self.mic = Mic::Idle;
            }
            Mic::Recording { since, .. } if now.duration_since(since) >= cfg.voice.max_duration => {
                log!("voice: stopped after voice.max_s");
                self.mic_stop(hub);
            }
            _ => {}
        }
        let layout = cfg.layout(self.device.id);
        let bound = |c: &str, g: Gesture| layout.is_bound(c, g);
        for (c, g) in self.rec.tick(now, &bound) {
            self.on_gesture(hub, c, g);
        }
    }

    /// Device gone or handed back: release anything held.
    fn reset(&mut self, hub: &Hub) {
        for (c, g) in self.rec.reset() {
            self.on_gesture(hub, c, g);
        }
        match self.mic {
            Mic::Primed { .. } => {
                self.voice.discard();
                self.mic = Mic::Idle;
            }
            Mic::Recording { .. } => self.mic_stop(hub),
            Mic::Idle => {}
        }
    }

    /// Switching devices: drop any dictation unheard (nothing is typed),
    /// then release held controls.
    fn discard(&mut self, hub: &Hub) {
        match self.mic {
            Mic::Primed { .. } => {
                self.voice.discard();
                self.mic = Mic::Idle;
            }
            Mic::Recording { .. } => self.mic_cancel(hub, "by switching devices"),
            Mic::Idle => {}
        }
        for (c, g) in self.rec.reset() {
            self.on_gesture(hub, c, g);
        }
    }

    /// Throw a recording away and say so.
    fn mic_cancel(&mut self, hub: &Hub, how: &str) {
        self.voice.discard();
        hub.registry
            .lock()
            .unwrap()
            .end("agentally", &self.voice_id);
        hub.publish(Event::Voice {
            state: VoiceState::Cancelled,
            detail: None,
        });
        log!("voice: recording cancelled {how}");
        self.mic = Mic::Idle;
    }

    /// A raw key press, before the recognizer. Returns true if voice input
    /// consumed it (stop or cancel a recording).
    fn mic_press(
        &mut self,
        hub: &Hub,
        cfg: &agentally_config::Config,
        b: &'static str,
        now: Instant,
    ) -> bool {
        match self.mic {
            Mic::Recording {
                control,
                hands_free,
                ..
            } => {
                if hands_free && control == b {
                    self.mic_stop(hub);
                } else if cfg.layout(self.device.id).voice_cancel() == Some(b) && control != b {
                    self.mic_cancel(hub, &format!("with {b}"));
                } else {
                    return false;
                }
                self.rec.swallow(b);
                true
            }
            Mic::Idle if cfg.layout(self.device.id).voice_starts_on(b) => {
                self.voice.start(&cfg.voice);
                self.mic = Mic::Primed {
                    control: b,
                    since: now,
                };
                false
            }
            _ => false,
        }
    }

    /// Voice side of a gesture. Returns true if it was consumed.
    fn mic_gesture(&mut self, hub: &Hub, control: &'static str, gesture: Gesture) -> bool {
        let cfg = hub.config();
        let action = cfg.layout(self.device.id).action(control, gesture);
        if *action == Bound::VoiceSubmit {
            self.voice_submit(hub, control, gesture);
            return true;
        }
        let starts = match (gesture, action) {
            (Gesture::Hold, Bound::Voice { deliver }) => Some((false, *deliver)),
            (Gesture::Tap | Gesture::Double, Bound::VoiceToggle { deliver }) => {
                Some((true, *deliver))
            }
            _ => None,
        };
        match (self.mic, starts) {
            (Mic::Primed { control: c, .. }, Some((hands_free, deliver))) if c == control => {
                self.mic_begin(hub, control, hands_free, deliver);
                true
            }
            (Mic::Primed { control: c, .. }, None) if c == control => {
                // Some other gesture on the voice key: not a recording after all.
                self.voice.discard();
                self.mic = Mic::Idle;
                false
            }
            (
                Mic::Recording {
                    control: c,
                    hands_free: false,
                    ..
                },
                _,
            ) if c == control && gesture == Gesture::Release => {
                self.mic_stop(hub);
                true
            }
            (Mic::Idle, Some((hands_free, deliver))) => {
                self.voice.start(&cfg.voice);
                self.mic_begin(hub, control, hands_free, deliver);
                true
            }
            (_, Some(_)) => true,
            _ => false,
        }
    }

    fn mic_begin(
        &mut self,
        hub: &Hub,
        control: &'static str,
        hands_free: bool,
        deliver: Option<DeliverMode>,
    ) {
        self.voice_seq += 1;
        self.voice_id = format!("voice-{}", self.voice_seq);
        let now = Instant::now();
        hub.registry.lock().unwrap().update(
            "agentally",
            &self.voice_id,
            AgentState::Listening,
            None,
            now,
        );
        hub.publish(Event::Voice {
            state: VoiceState::Recording,
            detail: None,
        });
        log!(
            "voice: recording ({})",
            if hands_free {
                "hands-free"
            } else {
                "push-to-talk"
            }
        );
        self.mic = Mic::Recording {
            control,
            hands_free,
            since: now,
            deliver,
        };
    }

    /// Stop and hand the audio to the transcriber; it ends the session.
    fn mic_stop(&mut self, hub: &Hub) {
        self.mic_finish(hub, false);
    }

    fn mic_finish(&mut self, hub: &Hub, submit: bool) {
        let Mic::Recording { deliver, .. } = self.mic else {
            return;
        };
        // The binding's own delivery, else the runtime switch, else the config.
        let mode = deliver.unwrap_or_else(|| hub.deliver_mode());
        let cfg = hub.config();
        let voice = cfg.voice.delivering(mode).unwrap_or_else(|e| {
            log!("voice: {e}; using voice.deliver");
            cfg.voice.clone()
        });
        self.voice.stop(self.voice_id.clone(), &voice, submit);
        self.mic = Mic::Idle;
    }

    /// `orca_next`: show the next agent's Orca terminal and make it the
    /// dictation target.
    fn orca_next(&mut self, hub: &Hub) {
        let pick = hub.registry.lock().unwrap().next_target(Instant::now());
        let Some(t) = pick else {
            notify(&self.notify_id, "No agent in an Orca terminal");
            return;
        };
        let Some(cli) = hub
            .config()
            .orca
            .cli
            .clone()
            .or(t.terminal.cli.clone())
            .or_else(|| crate::orca::cli(hub))
        else {
            notify(&self.notify_id, "No Orca CLI known: set orca.cli");
            return;
        };
        log!(
            "orca: showing {} ({}, {}/{})",
            t.terminal.handle,
            t.label,
            t.index,
            t.of
        );
        crate::orca::switch(cli, t.terminal.handle.clone());
        notify(
            &self.notify_id,
            &format!("{}: {} ({}/{})", t.label, t.state.name(), t.index, t.of),
        );
    }

    /// `voice_deliver_toggle`: flip the runtime delivery between typing and
    /// Orca, and say so on the desktop.
    fn toggle_delivery(&mut self, hub: &Hub) {
        let next = if hub.deliver_mode() == DeliverMode::Orca {
            DeliverMode::Type
        } else {
            DeliverMode::Orca
        };
        if let Err(e) = hub.set_deliver(Some(next)) {
            log!("voice: {e}");
            return;
        }
        let body = match next {
            DeliverMode::Orca => "Dictation goes to the waiting Orca agent",
            _ => "Dictation is typed at the cursor",
        };
        notify(&self.notify_id, body);
    }

    /// `voice_submit`: finish and submit a recording, or submit the text
    /// still being transcribed, or just press Return.
    fn voice_submit(&mut self, hub: &Hub, control: &'static str, gesture: Gesture) {
        if let Mic::Recording { .. } = self.mic {
            log!(
                "voice: finishing the recording and submitting ({control} {})",
                gesture.name()
            );
            self.mic_finish(hub, true);
        } else if self.voice.submit_pending() {
            log!("voice: will submit once the text is typed");
        } else if self.voice.submit_recent_orca() {
            // Enter went to the Orca terminal that got the last dictation.
        } else {
            let enter = agentally_config::keys::parse_combo("Return").expect("Return is a key");
            self.injector.send(Job::Run {
                action: Bound::Keys(vec![enter]),
                control,
                gesture,
            });
        }
    }

    fn on_gesture(&mut self, hub: &Hub, control: &'static str, gesture: Gesture) {
        // The AU05's controls keep their `gesture` event for older clients.
        if self.device.id == devices::AU05.id {
            if let Some(button) = Button::parse(control) {
                hub.publish(Event::Gesture {
                    control: button,
                    gesture,
                });
            }
        }
        hub.publish(Event::ControlGesture {
            device: self.device.id.into(),
            control: control.into(),
            gesture,
        });
        if self.mic_gesture(hub, control, gesture) {
            return;
        }
        let listen_id = format!("listen-{control}");
        if gesture == Gesture::Release {
            self.injector.send(Job::Release(control));
            hub.registry.lock().unwrap().end("agentally", &listen_id);
            return;
        }
        let action = hub
            .config()
            .layout(self.device.id)
            .action(control, gesture)
            .clone();
        match &action {
            Bound::None => return,
            Bound::VoiceDeliverToggle => {
                self.toggle_delivery(hub);
                return;
            }
            Bound::OrcaNext => {
                self.orca_next(hub);
                return;
            }
            Bound::Ack => {
                if hub.registry.lock().unwrap().acknowledge() {
                    log!("{control} {}: finished turns acknowledged", gesture.name());
                }
                return;
            }
            Bound::Hold {
                listening: true, ..
            } => {
                hub.registry.lock().unwrap().update(
                    "agentally",
                    &listen_id,
                    AgentState::Listening,
                    None,
                    Instant::now(),
                );
            }
            _ => {}
        }
        self.injector.send(Job::Run {
            action,
            control,
            gesture,
        });
    }
}

/// Best-effort notification through `osascript` (macOS cannot replace the
/// previous one this way).
#[cfg(target_os = "macos")]
fn notify(_last: &Arc<Mutex<Option<u32>>>, body: &str) {
    let mut cmd = std::process::Command::new("/usr/bin/osascript");
    // The text is an argument, never part of the script.
    cmd.args([
        "-e",
        "on run argv",
        "-e",
        "display notification (item 1 of argv) with title \"agentally\"",
        "-e",
        "end run",
    ])
    .arg(body)
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());
    std::thread::spawn(move || {
        let _ = cmd.output();
    });
}

/// Best-effort desktop notification that replaces the previous one; no
/// notification daemon just means no popup.
#[cfg(not(target_os = "macos"))]
fn notify(last: &Arc<Mutex<Option<u32>>>, body: &str) {
    let mut cmd = std::process::Command::new("notify-send");
    cmd.args([
        "-a",
        "agentally",
        "-t",
        "2500",
        "-e",
        "-p",
        "-i",
        "audio-input-microphone",
    ]);
    if let Some(id) = *last.lock().unwrap() {
        cmd.arg(format!("--replace-id={id}"));
    }
    cmd.args(["agentally", body])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let last = last.clone();
    std::thread::spawn(move || {
        if let Ok(out) = cmd.output() {
            if let Ok(id) = String::from_utf8_lossy(&out.stdout).trim().parse() {
                *last.lock().unwrap() = Some(id);
            }
        }
    });
}

fn timing(c: &agentally_config::Config) -> Timing {
    Timing {
        hold: c.gestures.hold,
        double_tap: c.gestures.double_tap,
        debounce: c.gestures.debounce,
    }
}

/// A driver behind a reference (`Option<&mut dyn Driver>` would tie the
/// object's lifetime to the borrow's, which an `Option` cannot coerce).
type DynDriver = dyn Driver + 'static;

/// Which device is active and what is remembered about them all.
struct Devices {
    /// `devices.json`; `None` without a home directory (nothing is saved).
    path: Option<PathBuf>,
    remembered: Remembered,
    /// Drivers of inactive devices, only asked whether theirs is present.
    probes: Vec<Box<dyn Driver>>,
    /// What a new driver is made with.
    engine: Config,
    stop: Arc<AtomicBool>,
    /// Whether a device id has a driver (injectable for tests).
    has_driver: fn(&str) -> bool,
    /// Builds the active driver, or a probe (injectable for tests).
    new_driver: DriverFn,
    new_probe: DriverFn,
    /// A `device.setup` is active and waiting for the device's first press.
    pending_setup: Option<&'static str>,
    /// When `pending_setup` was set; it expires [`SETUP_EXPIRES`] later.
    setup_at: Instant,
    /// The last answer of each probe of a device not set up, and when.
    probed: Vec<(&'static str, Instant, bool)>,
    /// What the `device` and `battery` events last said of the active
    /// device (drivers other than the AU05's).
    announced: Option<Announced>,
}

type DriverFn = fn(&str, &Config, &Arc<AtomicBool>) -> Option<Box<dyn Driver>>;

impl Devices {
    fn load(engine: Config, stop: Arc<AtomicBool>) -> Devices {
        let path = selection::state_dir().map(|d| d.join("devices.json"));
        let remembered = path
            .as_deref()
            .map_or_else(Remembered::upgrade_default, Remembered::load);
        Devices {
            path,
            remembered,
            probes: Vec::new(),
            engine,
            stop,
            has_driver,
            new_driver: driver_for,
            new_probe: probe_for,
            pending_setup: None,
            setup_at: Instant::now(),
            probed: Vec::new(),
            announced: None,
        }
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        if let Err(e) = self.remembered.save(path) {
            log!("cannot remember the device choice: {e}");
        }
    }

    fn automatic(&self) -> bool {
        self.remembered.choice == Choice::Auto
    }

    /// The ids of the devices attached now. The active device's own driver
    /// answers for it; devices without a driver are never present.
    fn present(&mut self, active: Option<&mut DynDriver>) -> Vec<&'static str> {
        self.present_at(active, Instant::now())
    }

    /// [`present`](Self::present) at `now`. A device that is not set up is
    /// probed at most every [`PROBE_NOT_SET_UP_EVERY`]; its last answer
    /// stands in between.
    fn present_at(
        &mut self,
        mut active: Option<&mut DynDriver>,
        now: Instant,
    ) -> Vec<&'static str> {
        let mut out = Vec::new();
        for d in devices::ALL {
            let here = match active.as_deref_mut() {
                Some(a) if a.kind().id == d.id => a.present(),
                _ if (self.has_driver)(d.id) => self.probe(d, now),
                _ => false,
            };
            if here {
                out.push(d.id);
            }
        }
        out
    }

    /// Whether an inactive device is there, by its probe.
    fn probe(&mut self, d: &'static DeviceKind, now: Instant) -> bool {
        let set_up = self.remembered.set_up.iter().any(|s| s == d.id);
        if !set_up {
            let recent = self.probed.iter().find(|(id, at, _)| {
                *id == d.id && now.saturating_duration_since(*at) < PROBE_NOT_SET_UP_EVERY
            });
            if let Some(&(_, _, here)) = recent {
                return here;
            }
        }
        if !self.probes.iter().any(|p| p.kind().id == d.id) {
            if let Some(p) = (self.new_probe)(d.id, &self.engine, &self.stop) {
                self.probes.push(p);
            }
        }
        let here = self
            .probes
            .iter_mut()
            .find(|p| p.kind().id == d.id)
            .is_some_and(|p| p.present());
        self.probed.retain(|(id, ..)| *id != d.id);
        if !set_up {
            self.probed.push((d.id, now, here));
        }
        here
    }

    /// The device to run per the remembered choice (`at_start`), with
    /// `present` the ids attached now.
    fn choose(&self, r: &Remembered, present: &[&str]) -> Option<&'static DeviceKind> {
        selection::at_start(r, &|id| present.contains(&id), &self.has_driver)
    }

    /// A new driver for `kind`, which becomes the active device.
    fn driver(&mut self, kind: &'static DeviceKind) -> Option<Box<dyn Driver>> {
        self.probes.retain(|p| p.kind().id != kind.id);
        (self.new_driver)(kind.id, &self.engine, &self.stop)
    }

    /// With nothing active: the device to run now, if any. Remembers it as
    /// the most recent.
    fn pick(&mut self) -> Option<Box<dyn Driver>> {
        let present = self.present(None);
        let kind = self.choose(&self.remembered, &present)?;
        let d = self.driver(kind)?;
        if self.remembered.recent.first().map(String::as_str) != Some(kind.id) {
            self.remembered.activated(kind.id);
            self.save();
        }
        log!(
            "device: {} ({})",
            kind.name,
            if self.automatic() {
                "chosen automatically"
            } else {
                "chosen by you"
            }
        );
        Some(d)
    }

    /// `device.use` and `device.setup`: check the request, switch if it
    /// names another device, remember the choice. The active device stays as
    /// it was on an error. A set-up skips the set-up check and waits for the
    /// device's first press (`note_input`); asking for any other device
    /// drops that wait. `device.remove`: see [`remove`](Self::remove).
    fn request(
        &mut self,
        request: DeviceRequest,
        driver: &mut Option<Box<dyn Driver>>,
        controls: &mut Controls,
        hub: &Hub,
    ) -> Result<(), String> {
        let (choice, setup) = match &request {
            DeviceRequest::Remove(id) => return self.remove(id, driver, controls, hub),
            DeviceRequest::Use(id) => (
                selection::check_use(id, &self.remembered, &self.has_driver)?,
                None,
            ),
            DeviceRequest::SetUp(id) => {
                let d = selection::check_setup(id, &self.has_driver)?;
                (Choice::Device(d.id.to_string()), Some(d.id))
            }
        };
        if self.pending_setup != setup {
            self.pending_setup = None;
        }
        let result = self.use_choice(choice, driver, controls, hub);
        if result.is_ok() {
            self.pending_setup = setup;
            if setup.is_some() {
                self.setup_at = Instant::now();
            }
        }
        result
    }

    /// `device.remove`: unpair a set-up device (through the active driver if
    /// it is the one, else its probe), then forget it and, if it was active,
    /// switch as `device.use` of the remembered choice would. Nothing changes
    /// on an error.
    fn remove(
        &mut self,
        id: &str,
        driver: &mut Option<Box<dyn Driver>>,
        controls: &mut Controls,
        hub: &Hub,
    ) -> Result<(), String> {
        let d = selection::check_remove(id, &self.remembered, &self.has_driver)?;
        match driver.as_mut().filter(|a| a.kind().id == d.id) {
            Some(active) => active.unpair()?,
            None => {
                if !self.probes.iter().any(|p| p.kind().id == d.id) {
                    if let Some(p) = (self.new_probe)(d.id, &self.engine, &self.stop) {
                        self.probes.push(p);
                    }
                }
                if let Some(p) = self.probes.iter_mut().find(|p| p.kind().id == d.id) {
                    p.unpair()?;
                }
            }
        }
        self.forget(d, driver, controls, hub)?;
        log!("device: {} removed", d.name);
        Ok(())
    }

    /// The set-up devices whose driver (the active one, or a probe) says
    /// the OS no longer pairs them are forgotten as `device.remove` would,
    /// without unpairing. True if any was. Not while a `device.setup` waits
    /// for the device's first press: that setup decides (a remote being
    /// replaced is briefly unpaired).
    fn forget_unpaired(
        &mut self,
        driver: &mut Option<Box<dyn Driver>>,
        controls: &mut Controls,
        hub: &Hub,
    ) -> bool {
        self.forget_unpaired_at(driver, controls, hub, Instant::now())
    }

    /// [`forget_unpaired`](Self::forget_unpaired) at `now`: a pending setup
    /// older than [`SETUP_EXPIRES`] is dropped first.
    fn forget_unpaired_at(
        &mut self,
        driver: &mut Option<Box<dyn Driver>>,
        controls: &mut Controls,
        hub: &Hub,
        now: Instant,
    ) -> bool {
        if let Some(id) = self.pending_setup {
            if now.saturating_duration_since(self.setup_at) >= SETUP_EXPIRES {
                log!(
                    "device: no press from {id} within {} minutes; its setup is over",
                    SETUP_EXPIRES.as_secs() / 60
                );
                self.pending_setup = None;
            }
        }
        let gone: Vec<&'static DeviceKind> = devices::ALL
            .iter()
            .copied()
            .filter(|d| self.remembered.set_up.iter().any(|s| s == d.id))
            .filter(|d| self.pending_setup != Some(d.id))
            .filter(|d| match driver.as_ref().filter(|a| a.kind().id == d.id) {
                Some(active) => active.unpaired(),
                None => self
                    .probes
                    .iter()
                    .find(|p| p.kind().id == d.id)
                    .is_some_and(|p| p.unpaired()),
            })
            .collect();
        for d in &gone {
            log!(
                "device: the {} is no longer paired; it is not set up any more",
                d.name
            );
            if let Err(e) = self.forget(d, driver, controls, hub) {
                log!("{e}");
            }
        }
        !gone.is_empty()
    }

    /// `d` is no longer set up: drop a set-up waiting for it, remember that,
    /// and if it was active switch per the remembered choice.
    fn forget(
        &mut self,
        d: &'static DeviceKind,
        driver: &mut Option<Box<dyn Driver>>,
        controls: &mut Controls,
        hub: &Hub,
    ) -> Result<(), String> {
        if self.pending_setup == Some(d.id) {
            self.pending_setup = None;
        }
        self.remembered.forget(d.id);
        self.save();
        if driver.as_ref().is_some_and(|a| a.kind().id == d.id) {
            self.use_choice(self.remembered.choice.clone(), driver, controls, hub)?;
        }
        Ok(())
    }

    /// The active device's input: its first press while a set-up waits for
    /// it marks the device set up. True when that changed what is shown.
    fn note_input(&mut self, active: &str, input: Input) -> bool {
        let Some(id) = self.pending_setup.filter(|id| *id == active) else {
            return false;
        };
        if !matches!(input, Input::Press(_)) {
            return false;
        }
        self.pending_setup = None;
        if !self.remembered.set_up.iter().any(|s| s == id) {
            self.remembered.set_up.push(id.to_string());
        }
        self.save();
        log!("device: {id} is set up");
        true
    }

    fn use_choice(
        &mut self,
        choice: Choice,
        driver: &mut Option<Box<dyn Driver>>,
        controls: &mut Controls,
        hub: &Hub,
    ) -> Result<(), String> {
        let mut r = self.remembered.clone();
        r.choice = choice;
        let present = self.present(driver.as_deref_mut());
        let target = self.choose(&r, &present);
        let current = driver.as_ref().map(|d| d.kind().id);
        match use_effect(
            current,
            &self.remembered.choice,
            target.map(|k| k.id),
            &r.choice,
        ) {
            UseEffect::NoOp => return Ok(()),
            // The same device stays open, dictation and held keys as they are.
            UseEffect::SaveChoiceOnly => {}
            UseEffect::Switch => switch(
                driver,
                || target.and_then(|k| self.driver(k)),
                controls,
                hub,
            ),
        }
        if let Some(k) = target {
            r.activated(k.id);
        }
        self.remembered = r;
        self.save();
        log!(
            "device: {} ({}, on request)",
            target.map_or("none", |k| k.name),
            if self.automatic() {
                "automatic"
            } else {
                "chosen"
            }
        );
        Ok(())
    }
}

/// What a `device.use` does to the running device.
#[derive(Debug, PartialEq, Eq)]
enum UseEffect {
    /// The same device, the same choice: nothing (the menus resend it).
    NoOp,
    /// The same device under another choice: remember it, leave the device
    /// and any dictation alone.
    SaveChoiceOnly,
    /// Another device (or none): hand over.
    Switch,
}

fn use_effect(
    current: Option<&str>,
    current_choice: &Choice,
    target: Option<&str>,
    new_choice: &Choice,
) -> UseEffect {
    if current != target {
        UseEffect::Switch
    } else if current_choice == new_choice {
        UseEffect::NoOp
    } else {
        UseEffect::SaveChoiceOnly
    }
}

/// Make `next` the active device and configure it.
fn activate(
    driver: &mut Option<Box<dyn Driver>>,
    mut next: Box<dyn Driver>,
    controls: &mut Controls,
    hub: &Hub,
) {
    controls.device = next.kind();
    controls.voice.set_device(next.kind().id);
    controls.apply(hub, Some(next.as_mut()));
    *driver = Some(next);
}

/// Hand the active device back and take `next` (none: nothing to drive):
/// dictation is discarded and held controls released before the old device
/// lets go, then the new one is built and opened if it is there (else the loop waits
/// for it).
fn switch(
    driver: &mut Option<Box<dyn Driver>>,
    next: impl FnOnce() -> Option<Box<dyn Driver>>,
    controls: &mut Controls,
    hub: &Hub,
) {
    controls.discard(hub);
    if let Some(mut old) = driver.take() {
        old.release(hub);
    }
    // Built only now: a constructor that reads state files never sees a
    // half-released predecessor.
    let Some(next) = next() else {
        controls.voice.set_device("");
        return;
    };
    activate(driver, next, controls, hub);
    if let Some(d) = driver.as_mut() {
        if let Err(e) = d.open(hub) {
            log!("{e}");
        }
    }
}

/// Stopping: release anything held, then give the device back.
fn finish(controls: &mut Controls, driver: Option<&mut DynDriver>, hub: &Hub) {
    controls.reset(hub);
    if let Some(d) = driver {
        d.release(hub);
    }
}

pub fn run(cfg: Config, hub: Arc<Hub>, stop: Arc<AtomicBool>, settings: Settings) {
    let mut devs = Devices::load(cfg, stop.clone());
    let mut driver = devs.pick();
    if driver.is_none() {
        log!("device: none to drive; looking again every second");
    }
    let device = driver.as_ref().map_or(&devices::AU05, |d| d.kind());
    let mut controls = Controls::new(&hub, device, settings);
    controls
        .voice
        .set_device(driver.as_ref().map_or("", |d| d.kind().id));
    controls.config_stamp = controls.stamp();
    controls.apply(&hub, driver.as_deref_mut());
    let mut last_agent: Option<AgentState> = None;
    let mut last_sessions: Option<u64> = None;
    let mut last_status = Instant::now();
    // When the set-up devices were last checked for being unpaired.
    let mut last_unpaired = Instant::now();
    let mut inputs = Vec::new();
    publish_status(&hub, driver.as_deref_mut(), &controls, &mut devs);

    while !stop.load(Ordering::Relaxed) {
        let request = hub.device_request.lock().unwrap().take();
        if let Some((request, reply)) = request {
            let r = devs.request(request, &mut driver, &mut controls, &hub);
            if r.is_ok() {
                // Status first: clients read it again on the event.
                publish_status(&hub, driver.as_deref_mut(), &controls, &mut devs);
                last_status = Instant::now();
                hub.publish(Event::ActiveDevice {
                    device: driver.as_ref().map(|d| d.kind().id.to_string()),
                });
            }
            let _ = reply.send(r);
            continue;
        }
        if last_unpaired.elapsed() >= STATUS_EVERY {
            last_unpaired = Instant::now();
            if devs.forget_unpaired(&mut driver, &mut controls, &hub) {
                // Status first: clients read it again on the event.
                publish_status(&hub, driver.as_deref_mut(), &controls, &mut devs);
                last_status = Instant::now();
                hub.publish(Event::ActiveDevice {
                    device: driver.as_ref().map(|d| d.kind().id.to_string()),
                });
            }
        }
        let Some(d) = driver.as_mut() else {
            // Nothing to drive: keep answering, and look again.
            controls.reload_if_changed(&hub, None, Instant::now());
            if let Some(next) = devs.pick() {
                activate(&mut driver, next, &mut controls, &hub);
                // Status first: clients read it again on the event.
                publish_status(&hub, driver.as_deref_mut(), &controls, &mut devs);
                last_status = Instant::now();
                hub.publish(Event::ActiveDevice {
                    device: Some(controls.device.id.into()),
                });
                continue;
            }
            publish_status(&hub, None, &controls, &mut devs);
            wait(&hub, &stop, RETRY);
            continue;
        };
        if !d.is_open() {
            match d.open(&hub) {
                Ok(true) => last_status = Instant::now() - STATUS_EVERY,
                Ok(false) => {
                    controls.reload_if_changed(&hub, Some(d.as_mut()), Instant::now());
                    publish_status(&hub, Some(d.as_mut()), &controls, &mut devs);
                    wait(&hub, &stop, RETRY);
                }
                Err(e) => lost(&hub, d.as_mut(), &mut controls, &mut devs, &stop, &e),
            }
            continue;
        }
        let now = Instant::now();
        let polled = d.poll(&hub, now, &mut inputs);
        let at = Instant::now();
        let mut marked = false;
        for input in inputs.drain(..) {
            marked |= devs.note_input(d.kind().id, input);
            controls.on_input(&hub, input, at);
        }
        if marked {
            set_up_marked(&hub, d.as_mut(), &controls, &mut devs);
            last_status = Instant::now();
        }
        if let Err(e) = polled {
            lost(&hub, d.as_mut(), &mut controls, &mut devs, &stop, &e);
            continue;
        }
        if stop.load(Ordering::Relaxed) {
            // A stop request cut the poll short: hand the device back first.
            continue;
        }
        controls.reload_if_changed(&hub, Some(d.as_mut()), now);
        controls.tick(&hub, now);
        let config = hub.config();
        let (agent, sessions, count) = {
            let mut r = hub.registry.lock().unwrap();
            r.expire(now);
            (r.aggregate(), r.signature(), r.len())
        };
        if last_sessions != Some(sessions) {
            if last_sessions.is_some() {
                hub.publish(Event::Sessions { count });
            }
            last_sessions = Some(sessions);
        }
        if last_agent != Some(agent) {
            log!(
                "agent state {} → LEDs {:?}",
                agent.name(),
                config.lights(agent).pattern
            );
            hub.publish(Event::Agent { state: agent });
            last_agent = Some(agent);
        }
        d.show(&config, agent);
        if now.duration_since(last_status) >= STATUS_EVERY {
            publish_status(&hub, Some(d.as_mut()), &controls, &mut devs);
            last_status = now;
        }
    }
    finish(&mut controls, driver.as_deref_mut(), &hub);
    publish_status(&hub, driver.as_deref_mut(), &controls, &mut devs);
}

/// The device went away, or could not be looked for: release anything held
/// and try again after a while.
fn lost(
    hub: &Hub,
    driver: &mut DynDriver,
    controls: &mut Controls,
    devs: &mut Devices,
    stop: &AtomicBool,
    why: &str,
) {
    controls.reset(hub);
    publish_status(hub, Some(driver), controls, devs);
    if !stop.load(Ordering::Relaxed) {
        log!("{why}");
        wait(hub, stop, RETRY);
    }
}

/// What the `device` and `battery` events last said of the active device.
#[derive(Debug, Clone, PartialEq)]
struct Announced {
    device: &'static str,
    connected: bool,
    battery: Option<Battery>,
}

/// The `device` and `battery` events that the active device's status `s`
/// calls for since `last`, for drivers other than the AU05's (its engine
/// sends its own, and nothing changes for it). The first snapshot of a
/// newly active device only sets `last`: `active_device` already tells
/// clients to read the status again.
fn announce(last: &mut Option<Announced>, active: Option<&'static str>, s: &Status) -> Vec<Event> {
    let Some(id) = active.filter(|id| *id != devices::AU05.id) else {
        *last = None;
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(prev) = last.as_ref().filter(|p| p.device == id) {
        if prev.connected != s.connected {
            out.push(Event::Device {
                connected: s.connected,
                key_unit_online: s.key_unit_online,
                mode: s.mode,
            });
        }
        // As the AU05's engine: only level and charging are news.
        if let Some(b) = s.battery {
            if prev
                .battery
                .is_none_or(|p| p.percent != b.percent || p.charging != b.charging)
            {
                out.push(Event::Battery { battery: b });
            }
        }
    }
    *last = Some(Announced {
        device: id,
        connected: s.connected,
        battery: s.battery,
    });
    out
}

/// A press marked the active device set up: the status shows it, and
/// `active_device` has the menus read it again (they drop "Set up …").
fn set_up_marked(hub: &Hub, driver: &mut DynDriver, controls: &Controls, devs: &mut Devices) {
    publish_status(hub, Some(&mut *driver), controls, devs);
    hub.publish(Event::ActiveDevice {
        device: Some(driver.kind().id.into()),
    });
}

/// The device-neutral fields; the active driver fills in its own.
fn publish_status(
    hub: &Hub,
    mut driver: Option<&mut DynDriver>,
    controls: &Controls,
    devs: &mut Devices,
) {
    // Take the registry lock once and release it before set_status: two
    // `lock()` temporaries in one expression would deadlock.
    let (agent_state, sessions) = {
        let r = hub.registry.lock().unwrap();
        (r.aggregate(), r.len())
    };
    let present = devs.present(driver.as_deref_mut());
    let active = driver.as_ref().map(|d| d.kind());
    let mut s = Status {
        api: agentally_api::API_VERSION,
        daemon: env!("CARGO_PKG_VERSION").into(),
        subscribers: 0,
        agent_state: Some(agent_state),
        sessions,
        config_path: controls
            .settings
            .config_path
            .as_ref()
            .map(|p| p.display().to_string()),
        config_error: controls.config_error.clone(),
        injection_error: controls.injector.error.lock().unwrap().clone(),
        voice_error: controls.voice.error.lock().unwrap().clone(),
        // Filled in live by Hub::status.
        voice_deliver: None,
        voice_deliver_switched: false,
        focus_app: None,
        profile: None,
        update: None,     // filled in by the hub
        problems: vec![], // filled in by the hub
        device: active.map(|k| device_info(k, devs.automatic())),
        devices: devices::ALL
            .iter()
            .map(|k| KnownDevice {
                id: k.id.into(),
                name: k.name.into(),
                set_up: devs.remembered.set_up.iter().any(|s| s == k.id),
                present: present.contains(&k.id),
                active: active.is_some_and(|a| a.id == k.id),
                supported: (devs.has_driver)(k.id),
            })
            .collect(),
        device_error: None,
        ..Status::default()
    };
    if let Some(d) = driver {
        d.fill_status(&mut s);
    }
    let events = announce(&mut devs.announced, active.map(|k| k.id), &s);
    hub.set_status(s);
    // Status first: clients read it again on the event.
    for e in events {
        hub.publish(e);
    }
}

fn device_info(k: &DeviceKind, automatic: bool) -> DeviceInfo {
    DeviceInfo {
        id: k.id.into(),
        name: k.name.into(),
        controls: k.controls.iter().map(|c| c.name.into()).collect(),
        lights: k.lights,
        battery: k.battery,
        settings: k.settings,
        automatic,
    }
}

/// Sleep `d`, cut short by a stop or a `device.use` request.
fn wait(hub: &Hub, stop: &AtomicBool, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end
        && !stop.load(Ordering::Relaxed)
        && hub.device_request.lock().unwrap().is_none()
    {
        sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::Receiver;

    #[test]
    fn use_of_the_active_device() {
        let dev = |s: &str| Choice::Device(s.to_string());
        // The menus resend the marked item: nothing happens.
        assert_eq!(
            use_effect(Some("au05"), &dev("au05"), Some("au05"), &dev("au05")),
            UseEffect::NoOp
        );
        assert_eq!(
            use_effect(Some("au05"), &Choice::Auto, Some("au05"), &Choice::Auto),
            UseEffect::NoOp
        );
        // Auto to an explicit pick of the same device: remember only.
        assert_eq!(
            use_effect(Some("au05"), &Choice::Auto, Some("au05"), &dev("au05")),
            UseEffect::SaveChoiceOnly
        );
        // Another device, or none: a switch.
        assert_eq!(
            use_effect(
                Some("au05"),
                &Choice::Auto,
                Some("siri_remote"),
                &dev("siri_remote")
            ),
            UseEffect::Switch
        );
        assert_eq!(
            use_effect(Some("au05"), &dev("au05"), None, &Choice::Auto),
            UseEffect::Switch
        );
        assert_eq!(
            use_effect(None, &Choice::Auto, None, &dev("au05")),
            UseEffect::SaveChoiceOnly
        );
        // Explicit to Auto with the same device: remember only.
        assert_eq!(
            use_effect(Some("au05"), &dev("au05"), Some("au05"), &Choice::Auto),
            UseEffect::SaveChoiceOnly
        );
    }

    type Log = Arc<Mutex<Vec<String>>>;

    /// Records its calls, after the hub events published before each one.
    struct Fake {
        kind: &'static DeviceKind,
        open: bool,
        log: Log,
        events: Arc<Mutex<Receiver<String>>>,
        /// What `unpair` answers.
        unpair: Result<(), String>,
        /// What `unpaired` answers.
        unpaired: bool,
    }

    impl Fake {
        fn note(&self, call: &str) {
            let mut log = self.log.lock().unwrap();
            log.extend(drain(&self.events));
            log.push(format!("{call} {}", self.kind.id));
        }
    }

    /// The events that show a reset: voice and gesture.
    fn drain(events: &Mutex<Receiver<String>>) -> Vec<String> {
        let rx = events.lock().unwrap();
        rx.try_iter()
            .filter_map(|line| match serde_json::from_str(&line) {
                Ok(agentally_api::Message::Event { event, .. }) => match event {
                    Event::Voice { state, .. } => Some(format!("voice {state:?}")),
                    Event::ControlGesture {
                        control, gesture, ..
                    } => Some(format!("{control} {}", gesture.name())),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    impl Driver for Fake {
        fn kind(&self) -> &'static DeviceKind {
            self.kind
        }
        fn present(&mut self) -> bool {
            true
        }
        fn open(&mut self, _hub: &Hub) -> Result<bool, String> {
            self.note("open");
            self.open = true;
            Ok(true)
        }
        fn is_open(&self) -> bool {
            self.open
        }
        fn poll(&mut self, _: &Hub, _: Instant, _: &mut Vec<Input>) -> Result<(), String> {
            Ok(())
        }
        fn configure(&mut self, _: &agentally_config::Config, _: &Settings) {}
        fn show(&mut self, _: &agentally_config::Config, _: AgentState) {}
        fn fill_status(&self, _: &mut Status) {}
        fn release(&mut self, _hub: &Hub) {
            self.note("release");
            self.open = false;
        }
        fn unpair(&mut self) -> Result<(), String> {
            self.note("unpair");
            self.unpair.clone()
        }
        fn unpaired(&self) -> bool {
            self.unpaired
        }
    }

    fn setup() -> (Arc<Hub>, Controls, Log, Events) {
        let hub = Arc::new(Hub::new(agentally_config::Config::builtin()));
        let events = Arc::new(Mutex::new(hub.subscribe()));
        let settings = Settings {
            config_path: None,
            idle_handoff_override: None,
        };
        let controls = Controls::new(&hub, &devices::AU05, settings);
        (hub, controls, Log::default(), events)
    }

    fn fake(kind: &'static DeviceKind, log: &Log, events: &Arc<Mutex<Receiver<String>>>) -> Fake {
        Fake {
            kind,
            open: true,
            log: log.clone(),
            events: events.clone(),
            unpair: Ok(()),
            unpaired: false,
        }
    }

    /// Hold `control` long enough that it counts as held.
    fn hold(controls: &mut Controls, control: &'static str) {
        let t = Instant::now();
        let any = |_: &str, _: Gesture| true;
        controls.rec.button(control, true, t, &any);
        let held = controls.rec.tick(t + Duration::from_secs(5), &any);
        assert_eq!(held, [(control, Gesture::Hold)]);
    }

    #[test]
    fn stopping_releases_held_keys_before_handing_the_device_back() {
        let (hub, mut controls, log, events) = setup();
        let mut driver = fake(&devices::AU05, &log, &events);
        hold(&mut controls, "key1");
        finish(&mut controls, Some(&mut driver), &hub);
        assert_eq!(*log.lock().unwrap(), ["key1 release", "release au05"]);
    }

    #[test]
    fn switching_discards_dictation_then_releases_the_old_device_then_opens_the_new() {
        let (hub, mut controls, log, events) = setup();
        let mut current: Option<Box<dyn Driver>> =
            Some(Box::new(fake(&devices::AU05, &log, &events)));
        hold(&mut controls, "key2");
        controls.mic_begin(&hub, "key1", true, None);
        drain(&events);
        let mut next = fake(&devices::SIRI_REMOTE, &log, &events);
        next.open = false;
        let build_log = log.clone();
        let build = move || {
            build_log.lock().unwrap().push("build siri_remote".into());
            Some(Box::new(next) as Box<dyn Driver>)
        };
        switch(&mut current, build, &mut controls, &hub);
        assert_eq!(
            *log.lock().unwrap(),
            [
                "voice Cancelled",
                "key2 release",
                "release au05",
                "build siri_remote",
                "open siri_remote"
            ]
        );
        assert_eq!(controls.device.id, "siri_remote");
        assert_eq!(controls.mic, Mic::Idle);
        assert!(current.is_some_and(|d| d.is_open()));
        // The dictation's listening session is gone: nothing left recording.
        assert_eq!(hub.registry.lock().unwrap().len(), 0);
    }

    fn driven(id: &str) -> bool {
        id == "au05" || id == "siri_remote"
    }

    type Events = Arc<Mutex<Receiver<String>>>;

    thread_local! {
        /// Where `new_fake`'s drivers log (set by the test on its thread).
        static FAKES: std::cell::RefCell<Option<(Log, Events)>> =
            const { std::cell::RefCell::new(None) };
        /// The ids whose `new_fake` drivers report `unpaired`.
        static UNPAIRED: std::cell::RefCell<Vec<&'static str>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    /// A closed `Fake` for any catalog id, logging to this thread's `FAKES`.
    fn new_fake(id: &str, _: &Config, _: &Arc<AtomicBool>) -> Option<Box<dyn Driver>> {
        let kind = devices::find(id)?;
        FAKES.with(|f| {
            let f = f.borrow();
            let (log, events) = f.as_ref()?;
            let mut d = fake(kind, log, events);
            d.open = false;
            d.unpaired = UNPAIRED.with(|u| u.borrow().contains(&kind.id));
            Some(Box::new(d) as Box<dyn Driver>)
        })
    }

    /// Devices with no state file, both devices driven, and a constructor
    /// that builds `Fake`s (see `FAKES`).
    fn devs() -> Devices {
        let mut d = Devices::load(Config::default(), Arc::new(AtomicBool::new(false)));
        d.path = None;
        d.remembered = Remembered::upgrade_default();
        d.has_driver = driven;
        d.new_driver = new_fake;
        d.new_probe = new_fake;
        d
    }

    #[test]
    fn setup_activates_and_marks_set_up_on_the_first_press() {
        let (hub, mut controls, log, events) = setup();
        let mut d = devs();
        FAKES.with(|f| *f.borrow_mut() = Some((log.clone(), events.clone())));
        let mut current: Option<Box<dyn Driver>> =
            Some(Box::new(fake(&devices::AU05, &log, &events)));
        d.request(
            DeviceRequest::SetUp("siri_remote".into()),
            &mut current,
            &mut controls,
            &hub,
        )
        .unwrap();
        assert_eq!(current.as_ref().unwrap().kind().id, "siri_remote");
        assert_eq!(d.remembered.choice, Choice::Device("siri_remote".into()));
        assert!(!d.remembered.set_up.iter().any(|s| s == "siri_remote"));
        assert_eq!(d.pending_setup, Some("siri_remote"));
        // A release or another device's press does not count.
        assert!(!d.note_input("siri_remote", Input::Release("select")));
        assert!(!d.note_input("au05", Input::Press("key1")));
        assert!(!d.remembered.set_up.iter().any(|s| s == "siri_remote"));
        assert!(d.note_input("siri_remote", Input::Press("select")));
        assert!(d.remembered.set_up.iter().any(|s| s == "siri_remote"));
        assert_eq!(d.pending_setup, None);
        assert!(!d.note_input("siri_remote", Input::Press("select")));
        assert_eq!(
            d.remembered
                .set_up
                .iter()
                .filter(|s| *s == "siri_remote")
                .count(),
            1
        );
    }

    #[test]
    fn setup_without_a_press_leaves_it_not_set_up() {
        let (hub, mut controls, log, events) = setup();
        let mut d = devs();
        FAKES.with(|f| *f.borrow_mut() = Some((log.clone(), events.clone())));
        let mut current: Option<Box<dyn Driver>> =
            Some(Box::new(fake(&devices::AU05, &log, &events)));
        d.request(
            DeviceRequest::SetUp("siri_remote".into()),
            &mut current,
            &mut controls,
            &hub,
        )
        .unwrap();
        d.request(
            DeviceRequest::Use("au05".into()),
            &mut current,
            &mut controls,
            &hub,
        )
        .unwrap();
        assert_eq!(d.pending_setup, None);
        assert!(!d.remembered.set_up.iter().any(|s| s == "siri_remote"));
        assert!(!d.note_input("siri_remote", Input::Press("select")));
        assert!(!d.remembered.set_up.iter().any(|s| s == "siri_remote"));
        // And `device use` still refuses it.
        let e = d
            .request(
                DeviceRequest::Use("siri_remote".into()),
                &mut current,
                &mut controls,
                &hub,
            )
            .unwrap_err();
        assert!(e.contains("agentally device setup siri_remote"), "{e}");
    }

    #[test]
    fn setup_of_an_unknown_or_driverless_device_is_an_error() {
        let (hub, mut controls, log, events) = setup();
        let mut d = devs();
        d.has_driver = |id| id == "au05";
        let mut current: Option<Box<dyn Driver>> =
            Some(Box::new(fake(&devices::AU05, &log, &events)));
        let mut ask = |id: &str| {
            d.request(
                DeviceRequest::SetUp(id.into()),
                &mut current,
                &mut controls,
                &hub,
            )
        };
        assert_eq!(ask("nope"), Err(devices::unknown_device("nope")));
        assert_eq!(
            ask("siri_remote"),
            Err("the Apple TV Siri Remote is not supported yet".into())
        );
        assert_eq!(d.pending_setup, None);
        assert_eq!(current.unwrap().kind().id, "au05");
    }

    /// `devs()` with both devices set up, `FAKES` logging to `log`, and
    /// `active` the active device (a `Fake`, open).
    fn both_set_up(
        active: &'static DeviceKind,
        log: &Log,
        events: &Events,
    ) -> (Devices, Option<Box<dyn Driver>>) {
        let mut d = devs();
        FAKES.with(|f| *f.borrow_mut() = Some((log.clone(), events.clone())));
        d.remembered.set_up.push("siri_remote".into());
        d.remembered.activated(active.id);
        (d, Some(Box::new(fake(active, log, events))))
    }

    fn set_up(d: &Devices, id: &str) -> bool {
        d.remembered.set_up.iter().any(|s| s == id)
    }

    #[test]
    fn remove_active_switches_to_another_set_up_device() {
        let (hub, mut controls, log, events) = setup();
        let (mut d, mut current) = both_set_up(&devices::SIRI_REMOTE, &log, &events);
        d.remembered.choice = Choice::Device("siri_remote".into());
        d.request(
            DeviceRequest::Remove("siri_remote".into()),
            &mut current,
            &mut controls,
            &hub,
        )
        .unwrap();
        assert_eq!(current.as_ref().unwrap().kind().id, "au05");
        assert_eq!(d.remembered.choice, Choice::Auto);
        assert!(!set_up(&d, "siri_remote"));
        assert!(!d.remembered.recent.iter().any(|s| s == "siri_remote"));
        assert_eq!(
            *log.lock().unwrap(),
            ["unpair siri_remote", "release siri_remote", "open au05"]
        );
    }

    #[test]
    fn remove_inactive_keeps_the_active_device() {
        let (hub, mut controls, log, events) = setup();
        let (mut d, mut current) = both_set_up(&devices::AU05, &log, &events);
        d.request(
            DeviceRequest::Remove("siri_remote".into()),
            &mut current,
            &mut controls,
            &hub,
        )
        .unwrap();
        assert_eq!(current.as_ref().unwrap().kind().id, "au05");
        assert!(!set_up(&d, "siri_remote"));
        assert!(set_up(&d, "au05"));
        assert_eq!(*log.lock().unwrap(), ["unpair siri_remote"]);
    }

    #[test]
    fn remove_drops_a_pending_setup() {
        let (hub, mut controls, log, events) = setup();
        let (mut d, mut current) = both_set_up(&devices::AU05, &log, &events);
        for request in [
            DeviceRequest::SetUp("siri_remote".into()),
            DeviceRequest::Remove("siri_remote".into()),
        ] {
            d.request(request, &mut current, &mut controls, &hub)
                .unwrap();
        }
        assert_eq!(d.pending_setup, None);
        assert_eq!(current.as_ref().unwrap().kind().id, "au05");
        // A press from the remote, as if it were still active, marks nothing.
        assert!(!d.note_input("siri_remote", Input::Press("select")));
        assert!(!set_up(&d, "siri_remote"));
    }

    #[test]
    fn failed_unpair_changes_nothing() {
        let (hub, mut controls, log, events) = setup();
        let (mut d, _) = both_set_up(&devices::SIRI_REMOTE, &log, &events);
        d.remembered.choice = Choice::Device("siri_remote".into());
        let mut remote = fake(&devices::SIRI_REMOTE, &log, &events);
        remote.unpair = Err("bluez said no".into());
        let mut current: Option<Box<dyn Driver>> = Some(Box::new(remote));
        let before = d.remembered.clone();
        assert_eq!(
            d.request(
                DeviceRequest::Remove("siri_remote".into()),
                &mut current,
                &mut controls,
                &hub,
            ),
            Err("bluez said no".into())
        );
        assert_eq!(d.remembered, before);
        assert_eq!(current.as_ref().unwrap().kind().id, "siri_remote");
        assert_eq!(*log.lock().unwrap(), ["unpair siri_remote"]);
    }

    #[test]
    fn remove_of_the_last_au05_is_refused() {
        let (hub, mut controls, log, events) = setup();
        let mut d = devs();
        let mut current: Option<Box<dyn Driver>> =
            Some(Box::new(fake(&devices::AU05, &log, &events)));
        assert_eq!(
            d.request(
                DeviceRequest::Remove("au05".into()),
                &mut current,
                &mut controls,
                &hub,
            ),
            Err("agentally needs a device that is set up; set up another one first.".into())
        );
        assert!(set_up(&d, "au05"));
        assert!(log.lock().unwrap().is_empty());
    }

    #[test]
    fn unpaired_set_up_device_is_forgotten() {
        let (hub, mut controls, log, events) = setup();
        let (mut d, _) = both_set_up(&devices::SIRI_REMOTE, &log, &events);
        d.remembered.choice = Choice::Device("siri_remote".into());
        let mut remote = fake(&devices::SIRI_REMOTE, &log, &events);
        remote.unpaired = true;
        let mut current: Option<Box<dyn Driver>> = Some(Box::new(remote));
        assert!(d.forget_unpaired(&mut current, &mut controls, &hub));
        assert!(!set_up(&d, "siri_remote"));
        assert_eq!(d.remembered.choice, Choice::Auto);
        assert_eq!(current.as_ref().unwrap().kind().id, "au05");
        assert!(!log.lock().unwrap().iter().any(|l| l.starts_with("unpair")));
        // Once forgotten, it is not forgotten again.
        assert!(!d.forget_unpaired(&mut current, &mut controls, &hub));
    }

    #[test]
    fn unpaired_waits_for_a_pending_setup() {
        let (hub, mut controls, log, events) = setup();
        let (mut d, mut current) = both_set_up(&devices::AU05, &log, &events);
        // The remote's driver reports unpaired (a replace's gap) while its
        // setup waits for the first press.
        UNPAIRED.with(|u| *u.borrow_mut() = vec!["siri_remote"]);
        d.request(
            DeviceRequest::SetUp("siri_remote".into()),
            &mut current,
            &mut controls,
            &hub,
        )
        .unwrap();
        assert_eq!(current.as_ref().unwrap().kind().id, "siri_remote");
        assert!(!d.forget_unpaired(&mut current, &mut controls, &hub));
        assert!(set_up(&d, "siri_remote"));
        assert_eq!(d.pending_setup, Some("siri_remote"));
        // Once the setup is over, it is forgotten.
        d.request(
            DeviceRequest::Use("au05".into()),
            &mut current,
            &mut controls,
            &hub,
        )
        .unwrap();
        d.present(current.as_deref_mut());
        assert!(d.forget_unpaired(&mut current, &mut controls, &hub));
        assert!(!set_up(&d, "siri_remote"));
        assert_eq!(current.as_ref().unwrap().kind().id, "au05");
        UNPAIRED.with(|u| u.borrow_mut().clear());
    }

    #[test]
    fn a_pending_setup_expires_after_three_minutes() {
        let (hub, mut controls, log, events) = setup();
        let (mut d, mut current) = both_set_up(&devices::AU05, &log, &events);
        UNPAIRED.with(|u| *u.borrow_mut() = vec!["siri_remote"]);
        d.request(
            DeviceRequest::SetUp("siri_remote".into()),
            &mut current,
            &mut controls,
            &hub,
        )
        .unwrap();
        let t = d.setup_at;
        // Still waiting just before: the remote stays set up.
        assert!(!d.forget_unpaired_at(
            &mut current,
            &mut controls,
            &hub,
            t + SETUP_EXPIRES - Duration::from_secs(1),
        ));
        assert_eq!(d.pending_setup, Some("siri_remote"));
        assert!(set_up(&d, "siri_remote"));
        // Expired: the setup is dropped and the unpaired remote forgotten.
        assert!(d.forget_unpaired_at(&mut current, &mut controls, &hub, t + SETUP_EXPIRES));
        assert_eq!(d.pending_setup, None);
        assert!(!set_up(&d, "siri_remote"));
        assert_eq!(current.as_ref().unwrap().kind().id, "au05");
        UNPAIRED.with(|u| u.borrow_mut().clear());
    }

    #[test]
    fn remove_of_the_only_set_up_remote_leaves_nothing_to_run() {
        let (hub, mut controls, log, events) = setup();
        let mut d = devs();
        FAKES.with(|f| *f.borrow_mut() = Some((log.clone(), events.clone())));
        d.remembered.set_up = vec!["siri_remote".into()];
        d.remembered.recent.clear();
        d.remembered.activated("siri_remote");
        d.remembered.choice = Choice::Device("siri_remote".into());
        let mut current: Option<Box<dyn Driver>> =
            Some(Box::new(fake(&devices::SIRI_REMOTE, &log, &events)));
        d.request(
            DeviceRequest::Remove("siri_remote".into()),
            &mut current,
            &mut controls,
            &hub,
        )
        .unwrap();
        assert!(current.is_none());
        assert_eq!(d.remembered.choice, Choice::Auto);
        assert!(d.remembered.set_up.is_empty());
        assert!(d.pick().is_none());
    }

    #[test]
    fn unpaired_ignores_devices_not_set_up() {
        let (hub, mut controls, log, events) = setup();
        let mut d = devs();
        FAKES.with(|f| *f.borrow_mut() = Some((log.clone(), events.clone())));
        UNPAIRED.with(|u| *u.borrow_mut() = vec!["siri_remote"]);
        let mut current: Option<Box<dyn Driver>> =
            Some(Box::new(fake(&devices::AU05, &log, &events)));
        // The remote's probe exists and reports unpaired.
        d.present(current.as_deref_mut());
        let before = d.remembered.clone();
        assert!(!d.forget_unpaired(&mut current, &mut controls, &hub));
        assert_eq!(d.remembered, before);
        assert_eq!(current.as_ref().unwrap().kind().id, "au05");
        // Set up, the same probe's answer forgets it.
        d.remembered.set_up.push("siri_remote".into());
        assert!(d.forget_unpaired(&mut current, &mut controls, &hub));
        assert!(!set_up(&d, "siri_remote"));
        assert_eq!(current.as_ref().unwrap().kind().id, "au05");
        assert!(log.lock().unwrap().is_empty());
        UNPAIRED.with(|u| u.borrow_mut().clear());
    }

    fn status(connected: bool, percent: Option<u8>) -> Status {
        Status {
            connected,
            battery: percent.map(|p| Battery {
                millivolts: 0,
                percent: Some(p),
                charging: None,
            }),
            ..Status::default()
        }
    }

    fn kinds(events: &[Event]) -> Vec<String> {
        events
            .iter()
            .map(|e| match e {
                Event::Device { connected, .. } => format!("device {connected}"),
                Event::Battery { battery } => format!("battery {:?}", battery.percent),
                other => format!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn a_remote_announces_connection_and_battery_changes() {
        let mut last = None;
        let remote = Some("siri_remote");
        // Newly active: `active_device` covers it.
        assert!(announce(&mut last, remote, &status(true, Some(80))).is_empty());
        assert!(announce(&mut last, remote, &status(true, Some(80))).is_empty());
        assert_eq!(
            kinds(&announce(&mut last, remote, &status(false, Some(80)))),
            ["device false"]
        );
        assert_eq!(
            kinds(&announce(&mut last, remote, &status(true, Some(79)))),
            ["device true", "battery Some(79)"]
        );
        // A battery first known later is news; one gone is not.
        let mut last = None;
        announce(&mut last, remote, &status(true, None));
        assert_eq!(
            kinds(&announce(&mut last, remote, &status(true, Some(50)))),
            ["battery Some(50)"]
        );
        assert!(announce(&mut last, remote, &status(true, None)).is_empty());
        // The event carries what the status says.
        let mut last = None;
        announce(&mut last, remote, &status(true, None));
        assert_eq!(
            announce(&mut last, remote, &status(false, None)),
            [Event::Device {
                connected: false,
                key_unit_online: None,
                mode: None
            }]
        );
    }

    #[test]
    fn the_au05_and_a_switch_announce_nothing_here() {
        let mut last = None;
        // The AU05's engine sends its own events.
        assert!(announce(&mut last, Some("au05"), &status(true, Some(80))).is_empty());
        assert!(announce(&mut last, Some("au05"), &status(false, Some(70))).is_empty());
        assert_eq!(last, None);
        // Another device became active: no event for the difference.
        announce(&mut last, Some("siri_remote"), &status(false, None));
        assert!(announce(&mut last, Some("au05"), &status(true, None)).is_empty());
        assert!(announce(&mut last, Some("siri_remote"), &status(true, Some(9))).is_empty());
        assert!(announce(&mut last, None, &status(false, None)).is_empty());
        assert_eq!(last, None);
    }

    #[test]
    fn marking_set_up_tells_the_menus() {
        let (hub, controls, log, events) = setup();
        let mut d = devs();
        let mut remote = fake(&devices::SIRI_REMOTE, &log, &events);
        let rx = hub.subscribe();
        d.remembered.set_up.push("siri_remote".into());
        set_up_marked(&hub, &mut remote, &controls, &mut d);
        assert!(hub
            .status()
            .devices
            .iter()
            .any(|k| k.id == "siri_remote" && k.set_up));
        let got: Vec<Event> = rx
            .try_iter()
            .filter_map(|l| match serde_json::from_str(&l) {
                Ok(agentally_api::Message::Event { event, .. }) => Some(event),
                _ => None,
            })
            .collect();
        assert_eq!(
            got,
            [Event::ActiveDevice {
                device: Some("siri_remote".into())
            }]
        );
    }

    thread_local! {
        /// How often `counted`'s probes were asked, and what they answer.
        static PROBED: std::cell::Cell<(usize, bool)> = const { std::cell::Cell::new((0, true)) };
    }

    /// A probe that counts its `present` calls in `PROBED`.
    struct Counted(&'static DeviceKind);

    impl Driver for Counted {
        fn kind(&self) -> &'static DeviceKind {
            self.0
        }
        fn present(&mut self) -> bool {
            PROBED.with(|p| {
                let (n, here) = p.get();
                p.set((n + 1, here));
                here
            })
        }
        fn open(&mut self, _: &Hub) -> Result<bool, String> {
            Ok(false)
        }
        fn is_open(&self) -> bool {
            false
        }
        fn poll(&mut self, _: &Hub, _: Instant, _: &mut Vec<Input>) -> Result<(), String> {
            Ok(())
        }
        fn configure(&mut self, _: &agentally_config::Config, _: &Settings) {}
        fn show(&mut self, _: &agentally_config::Config, _: AgentState) {}
        fn fill_status(&self, _: &mut Status) {}
        fn release(&mut self, _: &Hub) {}
    }

    fn counted(id: &str, _: &Config, _: &Arc<AtomicBool>) -> Option<Box<dyn Driver>> {
        Some(Box::new(Counted(devices::find(id)?)))
    }

    fn probed() -> usize {
        PROBED.with(|p| p.get().0)
    }

    #[test]
    fn a_device_not_set_up_is_probed_every_five_seconds() {
        let mut d = devs();
        d.has_driver = |id| id == "siri_remote";
        d.new_probe = counted;
        let t = Instant::now();
        assert_eq!(d.present_at(None, t), ["siri_remote"]);
        assert_eq!(probed(), 1);
        // The answer stands in between.
        PROBED.with(|p| p.set((1, false)));
        assert_eq!(
            d.present_at(None, t + Duration::from_secs(1)),
            ["siri_remote"]
        );
        assert_eq!(
            d.present_at(None, t + Duration::from_millis(4900)),
            ["siri_remote"]
        );
        assert_eq!(probed(), 1);
        assert!(d.present_at(None, t + Duration::from_secs(5)).is_empty());
        assert_eq!(probed(), 2);
        // Set up: asked every time.
        d.remembered.set_up.push("siri_remote".into());
        d.present_at(None, t + Duration::from_secs(5));
        d.present_at(None, t + Duration::from_secs(6));
        assert_eq!(probed(), 4);
    }

    #[test]
    fn switching_to_nothing_releases_the_old_device() {
        let (hub, mut controls, log, events) = setup();
        let mut current: Option<Box<dyn Driver>> =
            Some(Box::new(fake(&devices::AU05, &log, &events)));
        switch(&mut current, || None, &mut controls, &hub);
        assert_eq!(*log.lock().unwrap(), ["release au05"]);
        assert!(current.is_none());
    }
}
