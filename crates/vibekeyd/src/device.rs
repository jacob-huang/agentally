//! Device thread: finds the receiver, keeps both HID interfaces open, feeds
//! the [`Engine`] and carries out its actions. Reconnects on unplug.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use std::path::PathBuf;

use vibekey_api::{AgentState, Event, Status};
use vibekey_hid::{HidApi, InputWatch, Transport};

use crate::engine::{Action, Config, Engine};
use crate::hub::Hub;
use crate::lights::{self, Original};

const POLL: Duration = Duration::from_millis(20);
const RETRY: Duration = Duration::from_secs(1);
const STATUS_EVERY: Duration = Duration::from_millis(500);

pub fn run(cfg: Config, hub: Arc<Hub>, stop: Arc<AtomicBool>) {
    let saved = load_original();
    if let Some(p) = saved {
        eprintln!("found LED effects {p:?} saved by an unclean shutdown; will restore them on exit");
    }
    let mut engine = Engine::new(cfg, Instant::now(), saved);
    let mut last_agent: Option<AgentState> = None;
    let mut api: Option<HidApi> = None;
    let mut waiting_logged = false;
    publish_status(&hub, &engine, None);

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

        let mut ok = execute(engine.on_connect(Instant::now()), &mut transport, &hub);
        let mut last_status = Instant::now() - STATUS_EVERY;
        while ok {
            if stop.load(Ordering::Relaxed) {
                execute(engine.on_shutdown(), &mut transport, &hub);
                break;
            }
            let now = Instant::now();
            match transport.recv(POLL) {
                Ok(Some(frame)) => ok = execute(engine.on_frame(&frame, now), &mut transport, &hub),
                Ok(None) => {}
                Err(e) => {
                    // A signal interrupts the blocking read (EINTR); that is a
                    // stop request, not a lost device, so hand control back.
                    if stop.load(Ordering::Relaxed) {
                        execute(engine.on_shutdown(), &mut transport, &hub);
                        break;
                    }
                    eprintln!("vendor channel read failed: {e}");
                    break;
                }
            }
            let agent = {
                let mut r = hub.registry.lock().unwrap();
                r.expire(now);
                r.aggregate()
            };
            if last_agent != Some(agent) {
                eprintln!("agent state {} → LEDs {:?}", agent.name(), lights::pattern(agent));
                hub.publish(Event::Agent { state: agent });
                last_agent = Some(agent);
            }
            engine.set_pattern(lights::pattern(agent));
            engine.set_agent_active(agent != AgentState::Idle);
            if let Some(w) = watch.as_mut() {
                match w.saw_activity(Duration::ZERO) {
                    Ok(true) => ok &= execute(engine.on_native_report(now), &mut transport, &hub),
                    Ok(false) => {}
                    Err(_) if stop.load(Ordering::Relaxed) => continue,
                    Err(e) => {
                        eprintln!("standard interface read failed: {e}");
                        break;
                    }
                }
            }
            ok &= execute(engine.tick(now), &mut transport, &hub);
            if now.duration_since(last_status) >= STATUS_EVERY {
                publish_status(&hub, &engine, serial.clone());
                last_status = now;
            }
        }
        drop(watch);
        drop(transport);
        for a in engine.on_disconnect() {
            if let Action::Emit(e) = a {
                hub.publish(e);
            }
        }
        publish_status(&hub, &engine, None);
        if !stop.load(Ordering::Relaxed) {
            eprintln!("receiver closed; reconnecting");
            wait(&stop, RETRY);
        }
    }
}

/// Returns `false` if a write failed (device gone).
fn execute(actions: Vec<Action>, transport: &mut Transport, hub: &Hub) -> bool {
    for a in actions {
        match a {
            Action::Send(bytes) => {
                if let Err(e) = transport.send(&bytes) {
                    eprintln!("vendor channel write failed: {e}");
                    return false;
                }
            }
            Action::Emit(e) => {
                if matches!(e, Event::Button { pressed: true, .. }) {
                    // Touching the device counts as having seen finished turns.
                    if hub.registry.lock().unwrap().acknowledge() {
                        eprintln!("key press: finished turns acknowledged");
                    }
                }
                hub.publish(e)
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

fn publish_status(hub: &Hub, e: &Engine, serial: Option<String>) {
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
    });
}

fn wait(stop: &AtomicBool, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end && !stop.load(Ordering::Relaxed) {
        sleep(Duration::from_millis(50));
    }
}
