//! The Ulanzi Vibekey AU05 driver: finds the receiver, keeps both HID interfaces
//! open, feeds the [`Engine`] and carries out its actions. Its engine events
//! become [`Input`]s for the device loop, which reconnects on unplug.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use agentally_api::devices::{self, DeviceKind};
use agentally_api::{AgentState, Button, Event, Mode, Status};
use agentally_hid::{HidApi, InputWatch, Transport};

use crate::device::Settings;
use crate::driver::{Driver, Input, POLL};
use crate::engine::{Action, Config, Engine};
use crate::grab::Grab;
use crate::hub::Hub;
use crate::lights::Original;

/// Logged by the device loop when the receiver goes away.
const RECONNECTING: &str = "receiver closed; reconnecting";

/// One open receiver.
struct Conn {
    transport: Transport,
    serial: Option<String>,
    /// Holding interface 2 open also lets us see input while handed back.
    watch: Option<InputWatch>,
    grab: Option<Grab>,
    next_grab_try: Instant,
    repair: Option<crate::repair::Run>,
    dev_job: Option<crate::devsettings::Job>,
    last_mode: Option<Mode>,
}

pub struct Au05 {
    engine: Engine,
    stop: Arc<AtomicBool>,
    api: Option<HidApi>,
    conn: Option<Conn>,
    /// Inputs from the engine's events, handed out by the next `poll`.
    inputs: Vec<Input>,
    waiting_logged: bool,
    /// Why interface 2 is not grabbed (`None` while grabbed or unknown).
    grab_error: Option<String>,
    /// Another program that must close before the receiver is opened.
    conflict: Option<String>,
    #[cfg(target_os = "macos")]
    studio: crate::studio::Guard,
}

impl Au05 {
    pub fn new(cfg: Config, stop: Arc<AtomicBool>) -> Au05 {
        Au05::with_saved(cfg, stop, load_original(), true)
    }

    /// For asking `present` only: loads nothing and logs nothing, so the
    /// real driver built later is the one that reports the lights left by
    /// an earlier run.
    pub fn probe(cfg: Config, stop: Arc<AtomicBool>) -> Au05 {
        Au05::with_saved(cfg, stop, None, false)
    }

    fn with_saved(cfg: Config, stop: Arc<AtomicBool>, saved: Option<Original>, say: bool) -> Au05 {
        if let (true, Some(p)) = (say, saved) {
            // Left by a run that stopped while the key unit was out of reach (the
            // receiver on another computer, or a crash), so it could not restore.
            log!("LED effects {p:?} not restored yet by an earlier run; will restore them on exit");
        }
        Au05 {
            engine: Engine::new(cfg, Instant::now(), saved),
            stop,
            api: None,
            conn: None,
            inputs: Vec::new(),
            waiting_logged: false,
            grab_error: None,
            conflict: None,
            #[cfg(target_os = "macos")]
            studio: crate::studio::Guard::default(),
        }
    }

    /// One pass over the open receiver. Returns `false` if it went away.
    fn service(&mut self, hub: &Hub, now: Instant) -> bool {
        let (Some(c), Some(api)) = (self.conn.as_mut(), self.api.as_ref()) else {
            return true;
        };
        let engine = &mut self.engine;
        let inputs = &mut self.inputs;
        let mut ok = true;
        match c.transport.recv(POLL) {
            Ok(Some(frame)) => {
                if let Some(r) = c.repair.as_mut() {
                    r.record(&frame, now);
                }
                if let Some(j) = c.dev_job.as_mut() {
                    j.record(&frame);
                }
                ok = execute(engine.on_frame(&frame, now), &mut c.transport, hub, inputs)
            }
            Ok(None) => {}
            Err(e) => {
                // A signal interrupts the blocking read (EINTR); that is a
                // stop request, not a lost device: the device loop hands
                // control back.
                if self.stop.load(Ordering::Relaxed) {
                    return true;
                }
                log!("vendor channel read failed: {e}");
                return false;
            }
        }
        // One job at a time: a settings job and a repair step both
        // write to the device and read its replies.
        if c.repair.is_none() && c.dev_job.is_none() {
            if let Some((change, tx)) = hub.device_settings.lock().unwrap().take() {
                match crate::devsettings::Job::start(change, engine, now, tx) {
                    Ok(j) => c.dev_job = Some(j),
                    Err((e, tx)) => {
                        let _ = tx.send(Err(e));
                    }
                }
            }
        }
        if let Some(j) = c.dev_job.as_mut() {
            let (actions, done) = j.poll(engine, now);
            ok &= execute(actions, &mut c.transport, hub, inputs);
            if let Some(r) = done {
                let j = c.dev_job.take().unwrap();
                match (&r, j.change()) {
                    (Ok((_, true)), Some(c)) => log!("device setting changed: {c:?}"),
                    (Err(e), Some(c)) => log!("device setting {c:?} failed: {e}"),
                    _ => {}
                }
                j.finish(r);
            }
        }
        if c.repair.is_none() && c.dev_job.is_none() {
            if let Some((step, tx)) = hub.repair.lock().unwrap().take() {
                match crate::repair::Run::start(step, engine, now, tx) {
                    Ok(r) => {
                        log!("fix-lights: step {}", step.name());
                        c.repair = Some(r);
                    }
                    Err((e, tx)) => {
                        let _ = tx.send(Err(e));
                    }
                }
            }
        }
        if let Some(r) = c.repair.as_mut() {
            let (actions, done) = r.poll(engine, now);
            ok &= execute(actions, &mut c.transport, hub, inputs);
            if done {
                let r = c.repair.take().unwrap();
                log!("fix-lights: step {} done", r.step().name());
                r.finish();
            }
        }
        if hub.keys_refresh.swap(false, Ordering::Relaxed) {
            ok &= execute(engine.refresh_keys(), &mut c.transport, hub, inputs);
        }
        // Hold interface 2's input devices so a wake press is not typed
        // from the key table. The nodes can appear a moment after the
        // hidraw node, and permissions may arrive with a udev reload.
        if c.grab.is_none() && now >= c.next_grab_try {
            // macOS refuses the open until the user has given permission.
            if c.watch.is_none() {
                match InputWatch::open(api, c.transport.id()) {
                    Ok(w) => c.watch = Some(w),
                    Err(e) => {
                        let mut e = format!("standard interface not available: {e}");
                        if e.contains("0xE00002E2") {
                            // kIOReturnNotPermitted
                            e.push_str("; in System Settings > Privacy & Security, allow Agentally under Accessibility (and Input Monitoring, if listed)");
                        }
                        if self.grab_error.as_deref() != Some(&e) {
                            log!("{e}; no resume after an idle handoff until it is");
                        }
                        self.grab_error = Some(e);
                    }
                }
            }
            if let Some(w) = c.watch.as_ref() {
                match Grab::open(w.path()) {
                    Ok(g) => {
                        log!(
                            "holding the standard input devices {}",
                            g.paths().join(", ")
                        );
                        c.grab = Some(g);
                        self.grab_error = None;
                    }
                    Err(e) => {
                        if self.grab_error.as_deref() != Some(&e) {
                            log!("cannot hold the standard input devices ({e}); a wake press after an idle handoff also reaches the desktop");
                        }
                        self.grab_error = Some(e);
                    }
                }
            }
            c.next_grab_try = now + Duration::from_secs(10);
        }
        if let Some(g) = c.grab.as_mut() {
            g.drain();
        }
        if let Some(w) = c.watch.as_mut() {
            match w.read_reports() {
                Ok(r) if !r.is_empty() => {
                    ok &= execute(
                        engine.on_native_reports(&r, now),
                        &mut c.transport,
                        hub,
                        inputs,
                    )
                }
                Ok(_) => {}
                Err(_) if self.stop.load(Ordering::Relaxed) => return true,
                Err(e) => {
                    log!("standard interface read failed: {e}");
                    return false;
                }
            }
        }
        ok &= execute(engine.tick(now), &mut c.transport, hub, inputs);
        if engine.mode() != c.last_mode {
            if engine.mode() == Some(Mode::Native) {
                // Keys now go to the firmware; a held key's release won't reach us.
                inputs.push(Input::Lost);
            }
            c.last_mode = engine.mode();
        }
        ok
    }

    /// Let go of the receiver (gone, or handed back by `release`).
    fn close(&mut self, hub: &Hub) {
        let Some(c) = self.conn.take() else { return };
        if let Some(r) = c.repair {
            r.abort("the receiver went away during the step");
        }
        if let Some(j) = c.dev_job {
            j.finish(Err("the receiver went away".into()));
        }
        drop(c.grab);
        drop(c.watch);
        drop(c.transport);
        self.inputs.clear();
        for a in self.engine.on_disconnect() {
            if let Action::Emit(e) = a {
                hub.publish(e);
            }
        }
    }
}

impl Driver for Au05 {
    fn kind(&self) -> &'static DeviceKind {
        &devices::AU05
    }

    fn present(&mut self) -> bool {
        if self.conn.is_some() {
            return true;
        }
        if self.api.is_none() {
            self.api = HidApi::new().ok();
        }
        let Some(api) = self.api.as_mut() else {
            return false;
        };
        let _ = api.refresh_devices();
        !agentally_hid::enumerate(api).is_empty()
    }

    fn open(&mut self, hub: &Hub) -> Result<bool, String> {
        if self.conn.is_some() {
            return Ok(true);
        }
        let api = match self.api.as_mut() {
            Some(a) => {
                if let Err(e) = a.refresh_devices() {
                    log!("hidapi refresh failed: {e}");
                }
                a
            }
            None => match HidApi::new() {
                Ok(a) => self.api.insert(a),
                Err(e) => return Err(format!("hidapi init failed: {e}")),
            },
        };

        #[cfg(target_os = "macos")]
        {
            let conflict = !agentally_hid::enumerate(api).is_empty() && crate::studio::is_running();
            self.studio.update(conflict);
            self.conflict = conflict.then(|| crate::studio::CONFLICT.to_owned());
            if conflict {
                return Ok(false);
            }
        }
        let transport = match Transport::open_first(api) {
            Ok(t) => t,
            Err(e) => {
                if !self.waiting_logged {
                    log!("waiting for the AU05 receiver ({e})");
                    self.waiting_logged = true;
                }
                return Ok(false);
            }
        };
        self.waiting_logged = false;
        let serial = transport.id().serial.clone();
        log!(
            "opened vendor channel {} (serial {})",
            transport.id().path.to_string_lossy(),
            serial.as_deref().unwrap_or("?")
        );
        let mut c = Conn {
            transport,
            serial,
            watch: None,
            grab: None,
            next_grab_try: Instant::now(),
            repair: None,
            dev_job: None,
            last_mode: None,
        };
        self.grab_error = None;

        let ok = execute(
            self.engine.on_connect(Instant::now()),
            &mut c.transport,
            hub,
            &mut self.inputs,
        );
        c.last_mode = self.engine.mode();
        self.conn = Some(c);
        if !ok {
            self.close(hub);
            return Err(RECONNECTING.into());
        }
        Ok(true)
    }

    fn is_open(&self) -> bool {
        self.conn.is_some()
    }

    fn poll(&mut self, hub: &Hub, now: Instant, out: &mut Vec<Input>) -> Result<(), String> {
        let alive = self.service(hub, now);
        out.append(&mut self.inputs);
        if alive {
            return Ok(());
        }
        self.close(hub);
        Err(RECONNECTING.into())
    }

    fn configure(&mut self, cfg: &agentally_config::Config, settings: &Settings) {
        self.engine.set_idle_handoff(
            settings
                .idle_handoff_override
                .unwrap_or(cfg.device.idle_handoff),
        );
        self.engine
            .set_untested_firmware(cfg.device.untested_firmware);
    }

    fn show(&mut self, cfg: &agentally_config::Config, agent: AgentState) {
        let lights = cfg.lights(agent);
        let engine = &mut self.engine;
        if cfg.device.drive_lights {
            engine.set_pattern(lights.pattern);
            engine.set_steady(lights.steady);
            engine.set_brightness(lights.brightness, cfg.brightness_managed());
            engine.set_speed(lights.speed, cfg.speed_managed());
        } else {
            engine.clear_pattern();
        }
        engine.set_agent_active(agent != AgentState::Idle);
    }

    fn fill_status(&self, s: &mut Status) {
        let ago = |t: Option<Instant>| t.map(|t| t.elapsed().as_millis() as u64);
        let e = &self.engine;
        s.connected = e.connected();
        s.serial = self.conn.as_ref().and_then(|c| c.serial.clone());
        s.receiver_firmware = e.receiver_firmware().map(str::to_owned);
        s.key_unit_firmware = e.key_unit_firmware().map(str::to_owned);
        s.key_unit_online = e.key_unit_online();
        s.mode = e.mode();
        s.battery = e.battery();
        s.heartbeats_sent = e.heartbeats_sent();
        s.last_echo_ms_ago = ago(e.last_echo());
        s.last_input_ms_ago = ago(e.last_input());
        s.lights = e.lights();
        s.lighting_mode = e.lighting_mode();
        s.key_table = key_slots(e.key_table());
        s.key_table_age_ms = ago(e.key_table_read_at());
        s.input_grabbed = self.conn.as_ref().is_some_and(|c| c.grab.is_some());
        s.input_grab_error = self.grab_error.clone();
        s.conflict = self.conflict.clone();
    }

    fn release(&mut self, hub: &Hub) {
        if let Some(c) = self.conn.as_mut() {
            execute(
                self.engine.on_shutdown(),
                &mut c.transport,
                hub,
                &mut self.inputs,
            );
        }
        self.close(hub);
    }
}

/// Returns `false` if a write failed (device gone).
fn execute(
    actions: Vec<Action>,
    transport: &mut Transport,
    hub: &Hub,
    inputs: &mut Vec<Input>,
) -> bool {
    for a in actions {
        match a {
            Action::Send(bytes) => {
                if let Err(e) = transport.send(&bytes) {
                    log!("vendor channel write failed: {e}");
                    return false;
                }
            }
            Action::Emit(e) => {
                // The AU05's own events, published once here; the device
                // loop's `on_input` adds only the device-neutral ones.
                let input = match e {
                    Event::Button { button, pressed } if pressed => {
                        Some(Input::Press(button.name()))
                    }
                    Event::Button { button, .. } => Some(Input::Release(button.name())),
                    Event::Knob { delta } => Some(Input::Turn(Button::Knob.name(), delta)),
                    _ => None,
                };
                hub.publish(e);
                if let Some(input) = input {
                    inputs.push(input);
                }
            }
            Action::Log(line) => log!("{line}"),
            Action::SaveOriginal(p) => save_original(p),
        }
    }
    true
}

/// `original-lights.json` in the state directory.
fn original_path() -> Option<PathBuf> {
    Some(crate::selection::state_dir()?.join("original-lights.json"))
}

/// `{"kinds":[..4],"work_times":[..4]}`; a bare `[..4]` array is the
/// earlier format (effects only).
fn load_original() -> Option<Original> {
    let text = std::fs::read_to_string(original_path()?).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let four = |v: &serde_json::Value| -> Option<[u8; 4]> {
        let a = v.as_array().filter(|a| a.len() == 4)?;
        let mut out = [0u8; 4];
        for (o, x) in out.iter_mut().zip(a) {
            *o = u8::try_from(x.as_u64()?).ok()?;
        }
        Some(out)
    };
    let (kinds, work_times) = match v.get("kinds") {
        Some(k) => (four(k)?, v.get("work_times").and_then(four)),
        None => (four(&v)?, None),
    };
    kinds
        .iter()
        .all(|k| *k <= 2)
        .then_some(Original { kinds, work_times })
}

fn save_original(p: Option<Original>) {
    let Some(path) = original_path() else { return };
    let result = match p {
        Some(p) => path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| {
                let v = serde_json::json!({ "kinds": p.kinds, "work_times": p.work_times });
                std::fs::write(&path, v.to_string())
            }),
        None => match std::fs::remove_file(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        },
    };
    if let Err(e) = result {
        log!("cannot update {}: {e}", path.display());
    }
}

fn key_slots(t: &crate::native::Table) -> Vec<agentally_api::KeySlot> {
    if t.iter().any(Option::is_none) {
        return vec![];
    }
    let wake = crate::native::recognisable(t);
    ["key1", "key2", "key3", "knob", "knob_right", "knob_left"]
        .iter()
        .zip(t.iter())
        .enumerate()
        .map(|(i, (name, e))| agentally_api::KeySlot {
            control: (*name).into(),
            binding: crate::native::describe(e.as_deref().unwrap_or(&[])),
            wake: i < 4
                && wake.contains(&[Button::Key1, Button::Key2, Button::Key3, Button::Knob][i]),
        })
        .collect()
}
