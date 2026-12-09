//! Device thread: finds the receiver, keeps both HID interfaces open, feeds
//! the [`Engine`] and carries out its actions. Reconnects on unplug.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use vibekey_api::Status;
use vibekey_hid::{HidApi, InputWatch, Transport};

use crate::engine::{Action, Config, Engine};
use crate::hub::Hub;

const POLL: Duration = Duration::from_millis(20);
const RETRY: Duration = Duration::from_secs(1);
const STATUS_EVERY: Duration = Duration::from_millis(500);

pub fn run(cfg: Config, hub: Arc<Hub>, stop: Arc<AtomicBool>) {
    let mut engine = Engine::new(cfg, Instant::now());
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
            Action::Emit(e) => hub.publish(e),
            Action::Log(line) => eprintln!("{line}"),
        }
    }
    true
}

fn publish_status(hub: &Hub, e: &Engine, serial: Option<String>) {
    let ago = |t: Option<Instant>| t.map(|t| t.elapsed().as_millis() as u64);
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
    });
}

fn wait(stop: &AtomicBool, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end && !stop.load(Ordering::Relaxed) {
        sleep(Duration::from_millis(50));
    }
}
