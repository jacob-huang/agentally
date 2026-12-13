//! Device thread: finds the receiver, keeps both HID interfaces open, feeds
//! the [`Engine`] and carries out its actions; turns key events into
//! gestures and bound actions; applies the config and reloads it on change.
//! Reconnects on unplug.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

use agentally_api::{AgentState, Button, Event, Gesture, Mode, Status, VoiceState};
use agentally_config::{Action as Bound, DeliverMode};
use agentally_hid::{HidApi, InputWatch, Transport};

use crate::actions::{Injector, Job};
use crate::engine::{Action, Config, Engine};
use crate::gesture::{Recognizer, Timing};
use crate::grab::Grab;
use crate::hub::Hub;
use crate::lights::Original;
use crate::sessions::Timeouts;
use crate::voice::Voice;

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

/// Voice input as the device thread sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Mic {
    Idle,
    /// Capture started at key-down; the gesture is not known yet.
    Primed {
        control: Button,
        since: Instant,
    },
    /// `deliver`: the binding's own delivery, if it names one.
    Recording {
        control: Button,
        hands_free: bool,
        since: Instant,
        deliver: Option<DeliverMode>,
    },
}

/// Turns key events into gestures and actions, and owns config reloads.
struct Controls {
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
    /// Why interface 2 is not grabbed (`None` while grabbed or unknown).
    grab_error: Option<String>,
    grabbed: bool,
    /// Another program that must close before the receiver is opened.
    conflict: Option<String>,
}

impl Controls {
    fn apply(&mut self, hub: &Hub, engine: &mut Engine) {
        let c = hub.config();
        self.rec.set_timing(timing(&c));
        hub.registry.lock().unwrap().set_timeouts(Timeouts {
            working_stale: c.sessions.working_stale,
            done_decay: c.sessions.done_decay,
            forget: c.sessions.forget,
            select: c.orca.select,
        });
        engine.set_idle_handoff(
            self.settings
                .idle_handoff_override
                .unwrap_or(c.device.idle_handoff),
        );
        engine.set_untested_firmware(c.device.untested_firmware);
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
        let Some(path) = self.settings.config_path.clone() else {
            return;
        };
        match agentally_config::Config::load(&path) {
            Ok(c) => {
                hub.set_config(c);
                self.apply(hub, engine);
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

    /// Feed one engine event through the recognizer and act on gestures.
    fn on_event(&mut self, hub: &Hub, e: &Event, now: Instant) {
        let cfg = hub.config();
        if let Event::Button {
            button,
            pressed: true,
        } = e
        {
            if self.mic_press(hub, &cfg, *button, now) {
                return;
            }
        }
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
        match self.mic {
            Mic::Primed { .. } => {
                self.voice.discard();
                self.mic = Mic::Idle;
            }
            Mic::Recording { .. } => self.mic_stop(hub),
            Mic::Idle => {}
        }
    }

    /// A raw key press, before the recognizer. Returns true if voice input
    /// consumed it (stop or cancel a recording).
    fn mic_press(
        &mut self,
        hub: &Hub,
        cfg: &agentally_config::Config,
        b: Button,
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
                } else if cfg.voice.cancel == Some(b) && control != b {
                    self.voice.discard();
                    hub.registry
                        .lock()
                        .unwrap()
                        .end("agentally", &self.voice_id);
                    hub.publish(Event::Voice {
                        state: VoiceState::Cancelled,
                        detail: None,
                    });
                    log!("voice: recording cancelled with {}", b.name());
                    self.mic = Mic::Idle;
                } else {
                    return false;
                }
                self.rec.swallow(b);
                true
            }
            Mic::Idle if cfg.voice_starts_on(b) => {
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
    fn mic_gesture(&mut self, hub: &Hub, control: Button, gesture: Gesture) -> bool {
        let cfg = hub.config();
        let action = cfg.action(control, gesture);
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
        control: Button,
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
    fn voice_submit(&mut self, hub: &Hub, control: Button, gesture: Gesture) {
        if let Mic::Recording { .. } = self.mic {
            log!(
                "voice: finishing the recording and submitting ({} {})",
                control.name(),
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

    fn on_gesture(&mut self, hub: &Hub, control: Button, gesture: Gesture) {
        hub.publish(Event::Gesture { control, gesture });
        if self.mic_gesture(hub, control, gesture) {
            return;
        }
        let listen_id = format!("listen-{}", control.name());
        if gesture == Gesture::Release {
            self.injector.send(Job::Release(control));
            hub.registry.lock().unwrap().end("agentally", &listen_id);
            return;
        }
        let action = hub.config().action(control, gesture).clone();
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
                    log!(
                        "{} {}: finished turns acknowledged",
                        control.name(),
                        gesture.name()
                    );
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

pub fn run(cfg: Config, hub: Arc<Hub>, stop: Arc<AtomicBool>, settings: Settings) {
    let saved = load_original();
    if let Some(p) = saved {
        // Left by a run that stopped while the key unit was out of reach (the
        // receiver on another computer, or a crash), so it could not restore.
        log!("LED effects {p:?} not restored yet by an earlier run; will restore them on exit");
    }
    let mut engine = Engine::new(cfg, Instant::now(), saved);
    let injector = Injector::spawn();
    let mut controls = Controls {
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
        grab_error: None,
        grabbed: false,
        conflict: None,
    };
    controls.config_stamp = controls.stamp();
    controls.apply(&hub, &mut engine);
    let mut last_agent: Option<AgentState> = None;
    let mut last_sessions: Option<u64> = None;
    let mut api: Option<HidApi> = None;
    let mut waiting_logged = false;
    #[cfg(target_os = "macos")]
    let mut studio = crate::studio::Guard::default();
    publish_status(&hub, &engine, None, &controls);

    while !stop.load(Ordering::Relaxed) {
        let api_ref = match api.as_mut() {
            Some(a) => {
                if let Err(e) = a.refresh_devices() {
                    log!("hidapi refresh failed: {e}");
                }
                a
            }
            None => match HidApi::new() {
                Ok(a) => api.insert(a),
                Err(e) => {
                    log!("hidapi init failed: {e}");
                    wait(&stop, RETRY);
                    continue;
                }
            },
        };

        #[cfg(target_os = "macos")]
        {
            let conflict =
                !agentally_hid::enumerate(api_ref).is_empty() && crate::studio::is_running();
            studio.update(conflict);
            controls.conflict = conflict.then(|| crate::studio::CONFLICT.to_owned());
            if conflict {
                controls.reload_if_changed(&hub, &mut engine, Instant::now());
                publish_status(&hub, &engine, None, &controls);
                wait(&stop, RETRY);
                continue;
            }
        }
        let mut transport = match Transport::open_first(api_ref) {
            Ok(t) => t,
            Err(e) => {
                if !waiting_logged {
                    log!("waiting for the AU05 receiver ({e})");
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
        log!(
            "opened vendor channel {} (serial {})",
            transport.id().path.to_string_lossy(),
            serial.as_deref().unwrap_or("?")
        );
        // Holding interface 2 open also lets us see input while handed back.
        let mut watch: Option<InputWatch> = None;
        let mut grab: Option<Grab> = None;
        let mut next_grab_try = Instant::now();
        controls.grab_error = None;

        let mut ok = execute(
            engine.on_connect(Instant::now()),
            &mut transport,
            &hub,
            &mut controls,
        );
        let mut repair: Option<crate::repair::Run> = None;
        let mut dev_job: Option<crate::devsettings::Job> = None;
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
                Ok(Some(frame)) => {
                    if let Some(r) = repair.as_mut() {
                        r.record(&frame, now);
                    }
                    if let Some(j) = dev_job.as_mut() {
                        j.record(&frame);
                    }
                    ok = execute(
                        engine.on_frame(&frame, now),
                        &mut transport,
                        &hub,
                        &mut controls,
                    )
                }
                Ok(None) => {}
                Err(e) => {
                    // A signal interrupts the blocking read (EINTR); that is a
                    // stop request, not a lost device, so hand control back.
                    if stop.load(Ordering::Relaxed) {
                        controls.reset(&hub);
                        execute(engine.on_shutdown(), &mut transport, &hub, &mut controls);
                        break;
                    }
                    log!("vendor channel read failed: {e}");
                    break;
                }
            }
            controls.reload_if_changed(&hub, &mut engine, now);
            controls.tick(&hub, now);
            let cfg = hub.config();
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
            let lights = cfg.lights(agent);
            if last_agent != Some(agent) {
                log!("agent state {} → LEDs {:?}", agent.name(), lights.pattern);
                hub.publish(Event::Agent { state: agent });
                last_agent = Some(agent);
            }
            if cfg.device.drive_lights {
                engine.set_pattern(lights.pattern);
                engine.set_steady(lights.steady);
                engine.set_brightness(lights.brightness, cfg.brightness_managed());
                engine.set_speed(lights.speed, cfg.speed_managed());
            } else {
                engine.clear_pattern();
            }
            engine.set_agent_active(agent != AgentState::Idle);
            // One job at a time: a settings job and a repair step both
            // write to the device and read its replies.
            if repair.is_none() && dev_job.is_none() {
                if let Some((change, tx)) = hub.device_settings.lock().unwrap().take() {
                    match crate::devsettings::Job::start(change, &engine, now, tx) {
                        Ok(j) => dev_job = Some(j),
                        Err((e, tx)) => {
                            let _ = tx.send(Err(e));
                        }
                    }
                }
            }
            if let Some(j) = dev_job.as_mut() {
                let (actions, done) = j.poll(&mut engine, now);
                ok &= execute(actions, &mut transport, &hub, &mut controls);
                if let Some(r) = done {
                    let j = dev_job.take().unwrap();
                    match (&r, j.change()) {
                        (Ok((_, true)), Some(c)) => log!("device setting changed: {c:?}"),
                        (Err(e), Some(c)) => log!("device setting {c:?} failed: {e}"),
                        _ => {}
                    }
                    j.finish(r);
                }
            }
            if repair.is_none() && dev_job.is_none() {
                if let Some((step, tx)) = hub.repair.lock().unwrap().take() {
                    match crate::repair::Run::start(step, &engine, now, tx) {
                        Ok(r) => {
                            log!("fix-lights: step {}", step.name());
                            repair = Some(r);
                        }
                        Err((e, tx)) => {
                            let _ = tx.send(Err(e));
                        }
                    }
                }
            }
            if let Some(r) = repair.as_mut() {
                let (actions, done) = r.poll(&mut engine, now);
                ok &= execute(actions, &mut transport, &hub, &mut controls);
                if done {
                    let r = repair.take().unwrap();
                    log!("fix-lights: step {} done", r.step().name());
                    r.finish();
                }
            }
            if hub.keys_refresh.swap(false, Ordering::Relaxed) {
                ok &= execute(engine.refresh_keys(), &mut transport, &hub, &mut controls);
            }
            // Hold interface 2's input devices so a wake press is not typed
            // from the key table. The nodes can appear a moment after the
            // hidraw node, and permissions may arrive with a udev reload.
            if grab.is_none() && now >= next_grab_try {
                // macOS refuses the open until the user has given permission.
                if watch.is_none() {
                    match InputWatch::open(api_ref, transport.id()) {
                        Ok(w) => watch = Some(w),
                        Err(e) => {
                            let mut e = format!("standard interface not available: {e}");
                            if e.contains("0xE00002E2") {
                                // kIOReturnNotPermitted
                                e.push_str("; in System Settings > Privacy & Security, allow Agentally under Accessibility (and Input Monitoring, if listed)");
                            }
                            if controls.grab_error.as_deref() != Some(&e) {
                                log!("{e}; no resume after an idle handoff until it is");
                            }
                            controls.grab_error = Some(e);
                        }
                    }
                }
                if let Some(w) = watch.as_ref() {
                    match Grab::open(w.path()) {
                        Ok(g) => {
                            log!(
                                "holding the standard input devices {}",
                                g.paths().join(", ")
                            );
                            grab = Some(g);
                            controls.grab_error = None;
                        }
                        Err(e) => {
                            if controls.grab_error.as_deref() != Some(&e) {
                                log!("cannot hold the standard input devices ({e}); a wake press after an idle handoff also reaches the desktop");
                            }
                            controls.grab_error = Some(e);
                        }
                    }
                }
                next_grab_try = now + Duration::from_secs(10);
            }
            controls.grabbed = grab.is_some();
            if let Some(g) = grab.as_mut() {
                g.drain();
            }
            if let Some(w) = watch.as_mut() {
                match w.read_reports() {
                    Ok(r) if !r.is_empty() => {
                        ok &= execute(
                            engine.on_native_reports(&r, now),
                            &mut transport,
                            &hub,
                            &mut controls,
                        )
                    }
                    Ok(_) => {}
                    Err(_) if stop.load(Ordering::Relaxed) => continue,
                    Err(e) => {
                        log!("standard interface read failed: {e}");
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
        if let Some(r) = repair.take() {
            r.abort("the receiver went away during the step");
        }
        if let Some(j) = dev_job.take() {
            j.finish(Err("the receiver went away".into()));
        }
        drop(grab);
        controls.grabbed = false;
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
            log!("receiver closed; reconnecting");
            wait(&stop, RETRY);
        }
    }
}

/// Returns `false` if a write failed (device gone).
fn execute(
    actions: Vec<Action>,
    transport: &mut Transport,
    hub: &Hub,
    controls: &mut Controls,
) -> bool {
    let now = Instant::now();
    for a in actions {
        match a {
            Action::Send(bytes) => {
                if let Err(e) = transport.send(&bytes) {
                    log!("vendor channel write failed: {e}");
                    return false;
                }
            }
            Action::Emit(e) => {
                if matches!(e, Event::Button { pressed: true, .. })
                    && hub.config().sessions.ack_on_any_key
                {
                    // Touching the device counts as having seen finished turns.
                    if hub.registry.lock().unwrap().acknowledge() {
                        log!("key press: finished turns acknowledged");
                    }
                }
                hub.publish(e.clone());
                controls.on_event(hub, &e, now);
            }
            Action::Log(line) => log!("{line}"),
            Action::SaveOriginal(p) => save_original(p),
        }
    }
    true
}

/// `$XDG_STATE_HOME/agentally/original-lights.json` (default `~/.local/state`).
fn original_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("agentally").join("original-lights.json"))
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

fn publish_status(hub: &Hub, e: &Engine, serial: Option<String>, controls: &Controls) {
    let ago = |t: Option<Instant>| t.map(|t| t.elapsed().as_millis() as u64);
    // Take the registry lock once and release it before set_status: two
    // `lock()` temporaries in one expression would deadlock.
    let (agent_state, sessions) = {
        let r = hub.registry.lock().unwrap();
        (r.aggregate(), r.len())
    };
    hub.set_status(Status {
        api: agentally_api::API_VERSION,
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
        key_table: key_slots(e.key_table()),
        key_table_age_ms: ago(e.key_table_read_at()),
        input_grabbed: controls.grabbed,
        input_grab_error: controls.grab_error.clone(),
        update: None, // filled in by the hub
        conflict: controls.conflict.clone(),
        problems: vec![], // filled in by the hub
    });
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

fn wait(stop: &AtomicBool, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end && !stop.load(Ordering::Relaxed) {
        sleep(Duration::from_millis(50));
    }
}
