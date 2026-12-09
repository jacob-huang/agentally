//! Device thread: finds the receiver, keeps both HID interfaces open, feeds
//! the [`Engine`] and carries out its actions; turns key events into
//! gestures and bound actions; applies the config and reloads it on change.
//! Reconnects on unplug.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

use vibekey_api::{AgentState, Button, Event, Gesture, Mode, Status};
use vibekey_config::Action as Bound;
use vibekey_hid::{HidApi, InputWatch, Transport};

use crate::actions::{Injector, Job};
use crate::engine::{Action, Config, Engine};
use crate::gesture::{Recognizer, Timing};
use crate::hub::Hub;
use crate::lights::Original;
use crate::sessions::Timeouts;

const POLL: Duration = Duration::from_millis(20);
const RETRY: Duration = Duration::from_secs(1);
const STATUS_EVERY: Duration = Duration::from_millis(500);
const CONFIG_CHECK_EVERY: Duration = Duration::from_secs(1);

/// Where the config lives and what the command line overrides.
pub struct Settings {
    pub config_path: Option<PathBuf>,
    /// `--idle-handoff` given on the command line wins over the config.
    pub idle_handoff_override: Option<Option<Duration>>,
}

/// Turns key events into gestures and actions, and owns config reloads.
struct Controls {
    rec: Recognizer,
    injector: Injector,
    settings: Settings,
    config_stamp: Option<(SystemTime, u64)>,
    config_error: Option<String>,
    last_config_check: Instant,
}

impl Controls {
    fn apply(&mut self, hub: &Hub, engine: &mut Engine) {
        let c = hub.config();
        self.rec.set_timing(timing(&c));
        hub.registry.lock().unwrap().set_timeouts(Timeouts {
            working_stale: c.sessions.working_stale,
            done_decay: c.sessions.done_decay,
            forget: c.sessions.forget,
        });
        engine.set_idle_handoff(self.settings.idle_handoff_override.unwrap_or(c.device.idle_handoff));
    }

    fn stamp(&self) -> Option<(SystemTime, u64)> {
        let m = std::fs::metadata(self.settings.config_path.as_ref()?).ok()?;
        Some((m.modified().ok()?, m.len()))
    }

    fn reload_if_changed(&mut self, hub: &Hub, engine: &mut Engine, now: Instant) {
        if now.duration_since(self.last_config_check) < CONFIG_CHECK_EVERY {
            return;
        }
        self.last_config_check = now;
        let stamp = self.stamp();
        if stamp == self.config_stamp {
            return;
        }
        self.config_stamp = stamp;
        let Some(path) = self.settings.config_path.clone() else { return };
        match vibekey_config::Config::load(&path) {
            Ok(c) => {
                hub.set_config(c);
                self.apply(hub, engine);
                self.config_error = None;
                if stamp.is_some() {
                    eprintln!("config loaded from {}", path.display());
                } else {
                    eprintln!("no config at {}: using built-in defaults", path.display());
                }
            }
            Err(e) => {
                eprintln!("config not applied, keeping the previous one: {e}");
                self.config_error = Some(e);
            }
        }
    }

    /// Feed one engine event through the recognizer and act on gestures.
    fn on_event(&mut self, hub: &Hub, e: &Event, now: Instant) {
        let cfg = hub.config();
        let bound = |b: Button, g: Gesture| cfg.is_bound(b, g);
        let gestures = match e {
            Event::Button { button, pressed } => self.rec.button(*button, *pressed, now, &bound),
            Event::Knob { delta } => self.rec.knob(*delta, now),
            _ => return,
        };
        for (c, g) in gestures {
            self.on_gesture(hub, c, g);
        }
    }

    fn tick(&mut self, hub: &Hub, now: Instant) {
        let cfg = hub.config();
        let bound = |b: Button, g: Gesture| cfg.is_bound(b, g);
        for (c, g) in self.rec.tick(now, &bound) {
            self.on_gesture(hub, c, g);
        }
    }

    /// Device gone or handed back: release anything held.
    fn reset(&mut self, hub: &Hub) {
        for (c, g) in self.rec.reset() {
            self.on_gesture(hub, c, g);
        }
    }

    fn on_gesture(&mut self, hub: &Hub, control: Button, gesture: Gesture) {
        hub.publish(Event::Gesture { control, gesture });
        let listen_id = format!("listen-{}", control.name());
        if gesture == Gesture::Release {
            self.injector.send(Job::Release(control));
            hub.registry.lock().unwrap().end("vibekey", &listen_id);
            return;
        }
        let action = hub.config().action(control, gesture).clone();
        match &action {
            Bound::None => return,
            Bound::Ack => {
                if hub.registry.lock().unwrap().acknowledge() {
                    eprintln!("{} {}: finished turns acknowledged", control.name(), gesture.name());
                }
                return;
            }
            Bound::Hold { listening: true, .. } => {
                hub.registry
                    .lock()
                    .unwrap()
                    .update("vibekey", &listen_id, AgentState::Listening, None, Instant::now());
            }
            _ => {}
        }
        self.injector.send(Job::Run { action, control, gesture });
    }
}

fn timing(c: &vibekey_config::Config) -> Timing {
    Timing { hold: c.gestures.hold, double_tap: c.gestures.double_tap, debounce: c.gestures.debounce }
}

pub fn run(cfg: Config, hub: Arc<Hub>, stop: Arc<AtomicBool>, settings: Settings) {
    let saved = load_original();
    if let Some(p) = saved {
        eprintln!("found LED effects {p:?} saved by an unclean shutdown; will restore them on exit");
    }
    let mut engine = Engine::new(cfg, Instant::now(), saved);
    let mut controls = Controls {
        rec: Recognizer::new(timing(&hub.config())),
        injector: Injector::spawn(),
        settings,
        config_stamp: None,
        config_error: None,
        last_config_check: Instant::now(),
    };
    controls.config_stamp = controls.stamp();
    controls.apply(&hub, &mut engine);
    let mut last_agent: Option<AgentState> = None;
    let mut api: Option<HidApi> = None;
    let mut waiting_logged = false;
    publish_status(&hub, &engine, None, &controls);

    while !stop.load(Ordering::Relaxed) {
        let api_ref = match api.as_mut() {
            Some(a) => {
                if let Err(e) = a.refresh_devices() {
                    eprintln!("hidapi refresh failed: {e}");
                }
                a
            }
            None => match HidApi::new() {
                Ok(a) => api.insert(a),
                Err(e) => {
                    eprintln!("hidapi init failed: {e}");
                    wait(&stop, RETRY);
                    continue;
                }
            },
        };

        let mut transport = match Transport::open_first(api_ref) {
            Ok(t) => t,
            Err(e) => {
                if !waiting_logged {
                    eprintln!("waiting for the AU05 receiver ({e})");
                    waiting_logged = true;
                }
                controls.reload_if_changed(&hub, &mut engine, Instant::now());
                publish_status(&hub, &engine, None, &controls);
                wait(&stop, RETRY);
                continue;
            }
        };
        waiting_logged = false;
        let serial = transport.id().serial.clone();
        eprintln!(
            "opened vendor channel {} (serial {})",
            transport.id().path.to_string_lossy(),
            serial.as_deref().unwrap_or("?")
        );
        // Holding interface 2 open also lets us see input while handed back.
        let mut watch = match InputWatch::open(api_ref, transport.id()) {
            Ok(w) => Some(w),
            Err(e) => {
                eprintln!("standard interface not available ({e}); idle resume disabled");
                None
            }
        };

        let mut ok = execute(engine.on_connect(Instant::now()), &mut transport, &hub, &mut controls);
        let mut last_status = Instant::now() - STATUS_EVERY;
        let mut last_mode = engine.mode();
        while ok {
            if stop.load(Ordering::Relaxed) {
                controls.reset(&hub);
                execute(engine.on_shutdown(), &mut transport, &hub, &mut controls);
                break;
            }
            let now = Instant::now();
            match transport.recv(POLL) {
                Ok(Some(frame)) => ok = execute(engine.on_frame(&frame, now), &mut transport, &hub, &mut controls),
                Ok(None) => {}
                Err(e) => {
                    // A signal interrupts the blocking read (EINTR); that is a
                    // stop request, not a lost device, so hand control back.
                    if stop.load(Ordering::Relaxed) {
                        controls.reset(&hub);
                        execute(engine.on_shutdown(), &mut transport, &hub, &mut controls);
                        break;
                    }
                    eprintln!("vendor channel read failed: {e}");
                    break;
                }
            }
            controls.reload_if_changed(&hub, &mut engine, now);
            controls.tick(&hub, now);
            let cfg = hub.config();
            let agent = {
                let mut r = hub.registry.lock().unwrap();
                r.expire(now);
                r.aggregate()
            };
            let lights = cfg.lights(agent);
            if last_agent != Some(agent) {
                eprintln!("agent state {} → LEDs {:?}", agent.name(), lights.pattern);
                hub.publish(Event::Agent { state: agent });
                last_agent = Some(agent);
            }
            if cfg.device.drive_lights {
                engine.set_pattern(lights.pattern);
                engine.set_steady(lights.steady);
            } else {
                engine.clear_pattern();
            }
            engine.set_agent_active(agent != AgentState::Idle);
            if let Some(w) = watch.as_mut() {
                match w.saw_activity(Duration::ZERO) {
                    Ok(true) => ok &= execute(engine.on_native_report(now), &mut transport, &hub, &mut controls),
                    Ok(false) => {}
                    Err(_) if stop.load(Ordering::Relaxed) => continue,
                    Err(e) => {
                        eprintln!("standard interface read failed: {e}");
                        break;
                    }
                }
            }
            ok &= execute(engine.tick(now), &mut transport, &hub, &mut controls);
            if engine.mode() != last_mode {
                if engine.mode() == Some(Mode::Native) {
                    // Keys now go to the firmware; a held key's release won't reach us.
                    controls.reset(&hub);
                }
                last_mode = engine.mode();
            }
            if now.duration_since(last_status) >= STATUS_EVERY {
                publish_status(&hub, &engine, serial.clone(), &controls);
                last_status = now;
            }
        }
        drop(watch);
        drop(transport);
        controls.reset(&hub);
        for a in engine.on_disconnect() {
            if let Action::Emit(e) = a {
                hub.publish(e);
            }
        }
        publish_status(&hub, &engine, None, &controls);
        if !stop.load(Ordering::Relaxed) {
            eprintln!("receiver closed; reconnecting");
            wait(&stop, RETRY);
        }
    }
}

/// Returns `false` if a write failed (device gone).
fn execute(actions: Vec<Action>, transport: &mut Transport, hub: &Hub, controls: &mut Controls) -> bool {
    let now = Instant::now();
    for a in actions {
        match a {
            Action::Send(bytes) => {
                if let Err(e) = transport.send(&bytes) {
                    eprintln!("vendor channel write failed: {e}");
                    return false;
                }
            }
            Action::Emit(e) => {
                if matches!(e, Event::Button { pressed: true, .. }) && hub.config().sessions.ack_on_any_key {
                    // Touching the device counts as having seen finished turns.
                    if hub.registry.lock().unwrap().acknowledge() {
                        eprintln!("key press: finished turns acknowledged");
                    }
                }
                hub.publish(e.clone());
                controls.on_event(hub, &e, now);
            }
            Action::Log(line) => eprintln!("{line}"),
            Action::SaveOriginal(p) => save_original(p),
        }
    }
    true
}

/// `$XDG_STATE_HOME/vibekey/original-lights.json` (default `~/.local/state`).
fn original_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("vibekey").join("original-lights.json"))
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
    kinds.iter().all(|k| *k <= 2).then_some(Original { kinds, work_times })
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
        eprintln!("cannot update {}: {e}", path.display());
    }
}

fn publish_status(hub: &Hub, e: &Engine, serial: Option<String>, controls: &Controls) {
    let ago = |t: Option<Instant>| t.map(|t| t.elapsed().as_millis() as u64);
    // Take the registry lock once and release it before set_status: two
    // `lock()` temporaries in one expression would deadlock.
    let (agent_state, sessions) = {
        let r = hub.registry.lock().unwrap();
        (r.aggregate(), r.len())
    };
    hub.set_status(Status {
        daemon: env!("CARGO_PKG_VERSION").into(),
        connected: e.connected(),
        serial,
        receiver_firmware: e.receiver_firmware().map(str::to_owned),
        key_unit_firmware: e.key_unit_firmware().map(str::to_owned),
        key_unit_online: e.key_unit_online(),
        mode: e.mode(),
        battery: e.battery(),
        heartbeats_sent: e.heartbeats_sent(),
        last_echo_ms_ago: ago(e.last_echo()),
        last_input_ms_ago: ago(e.last_input()),
        subscribers: 0,
        agent_state: Some(agent_state),
        sessions,
        lights: e.lights(),
        lighting_mode: e.lighting_mode(),
        config_path: controls.settings.config_path.as_ref().map(|p| p.display().to_string()),
        config_error: controls.config_error.clone(),
        injection_error: controls.injector.error.lock().unwrap().clone(),
    });
}

fn wait(stop: &AtomicBool, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end && !stop.load(Ordering::Relaxed) {
        sleep(Duration::from_millis(50));
    }
}
