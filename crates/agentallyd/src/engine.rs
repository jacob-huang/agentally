//! Device policy with no I/O: heartbeat schedule, idle handoff, polling and
//! frame interpretation. The device thread feeds it frames and clock ticks and
//! carries out the returned [`Action`]s, so all of this is testable offline.
//!
//! Behaviour is grounded in `docs/PROTOCOL.md` section 7:
//! - heartbeat `06 01 23 00 01` every 0.8 s puts the unit in vendor mode
//!   (controls arrive as `8b 10` events, nothing is typed);
//! - the heartbeat also keeps the key unit out of standby, so after
//!   `idle_handoff` without input we send host-online `00`, stop the heartbeat
//!   and let the firmware drive the keys natively;
//! - any report on the standard interface while handed back means the user
//!   touched the unit: resume vendor mode;
//! - while an agent is active (not idle) we never hand back, and resume
//!   vendor mode if handed back: the firmware ignores host-driven LED
//!   effects once host-online is `00` (verified on 4.6.3);
//! - lights: the caller sets a desired [`Pattern`]; the engine reads the
//!   lighting record, writes only the per-LED effect fields that differ (as
//!   Ulanzi Studio does), and restores the original effects on shutdown.

use std::time::{Duration, Instant};

use agentally_api::{Battery, Button, Event, Mode};
use agentally_proto::{keyconfig, settings, status, Control, Lighting, VendorKeyEvent};

use crate::native::{self, Table};

use crate::lights::{Original, Pattern, OFF, WORK_TIME_STEADY};

/// Minimum spacing between lighting write bursts (coalesces rapid hook events).
const LIGHT_WRITE_SPACING: Duration = Duration::from_millis(250);
/// Native reports this soon after resuming are the wake press itself.
const RESUME_GRACE: Duration = Duration::from_millis(1500);
/// A wake press whose release never arrives is released after this long.
const WAKE_HOLD_LIMIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct Config {
    pub heartbeat_interval: Duration,
    /// `None` keeps vendor mode forever (drains the key unit's battery).
    pub idle_handoff: Option<Duration>,
    /// How often to ask the receiver whether the key unit is reachable.
    pub online_poll: Duration,
    /// How often to refresh battery and charging state.
    pub battery_poll: Duration,
    /// Write the LEDs on key-unit firmware outside `TESTED_FIRMWARE`.
    pub untested_firmware: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            heartbeat_interval: Duration::from_millis(800),
            idle_handoff: Some(Duration::from_secs(300)),
            online_poll: Duration::from_secs(5),
            battery_poll: Duration::from_secs(60),
            untested_firmware: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Send this plaintext request on the vendor channel.
    Send(Vec<u8>),
    /// Publish to subscribers.
    Emit(Event),
    /// Diagnostic line for the journal.
    Log(String),
    /// Persist (Some) or clear (None) the user's original LED effects, so a
    /// crash does not lose them.
    SaveOriginal(Option<Original>),
}

#[derive(Debug)]
pub struct Engine {
    cfg: Config,
    connected: bool,
    mode: Mode,
    key_unit_online: Option<bool>,
    battery: Option<Battery>,
    receiver_firmware: Option<String>,
    key_unit_firmware: Option<String>,
    next_heartbeat: Instant,
    next_online_poll: Instant,
    /// When the receiver was opened; `None` while it is not.
    connected_at: Option<Instant>,
    next_battery_poll: Instant,
    last_input: Option<Instant>,
    /// Start of the idle window (last input, connect, or resume).
    idle_since: Instant,
    last_echo: Option<Instant>,
    heartbeats_sent: u64,
    lighting: Option<Lighting>,
    original: Option<Original>,
    desired: Option<Pattern>,
    steady: bool,
    /// Brightness of the desired state, if it has its own.
    brightness: Option<u8>,
    /// Some state has its own brightness: write the keypad's own (the
    /// record's overall brightness) to the LEDs in the others.
    manage_brightness: bool,
    /// Brightness is no longer managed: write the keypad's own once more,
    /// then stop.
    unmanage_pending: bool,
    /// Breathing level of the desired state, if it sets a speed.
    level: Option<u8>,
    /// Some state sets a speed: write the keypad's own level (key 1's,
    /// which never shows in Active mode and is never written) to keys 2,
    /// 3 and the knob in the others.
    manage_level: bool,
    /// Speed is no longer managed: write the keypad's own level once more,
    /// then stop.
    unmanage_level_pending: bool,
    agent_active: bool,
    stopped: bool,
    next_light_write: Instant,
    mode_warned: bool,
    firmware_warned: bool,
    resumed_at: Option<Instant>,
    /// Rewrite every lit LED's effect at the next light write: after the key
    /// unit comes online (power cycle, wake) or vendor mode resumes, the
    /// firmware shows nothing until each LED is written, even if its record
    /// already holds the right effect.
    relight: bool,
    /// The on-device key table (the firmware's fallback), read once the key
    /// unit is online. Never written.
    keys: Table,
    keys_read_at: Option<Instant>,
    /// A control whose native press woke vendor mode and counts as pressed
    /// until its release arrives (natively or as a vendor event).
    wake: Option<(Button, Instant)>,
    /// Woke from native input without knowing the control yet; later
    /// reports within `RESUME_GRACE` may still name it (a combo's key
    /// report follows its modifier report).
    wake_open: bool,
    /// LED effects and work times as we last knew them when the receiver
    /// went away. If the record reads differently after reconnecting,
    /// something else (Ulanzi Studio on another computer) changed it, and
    /// that becomes the setting to restore.
    left_behind: Option<([u8; 4], [u8; 4])>,
    /// Every (effect, work time) this run has written to each LED. A value
    /// read after a reconnect that is one of these is ours (a write that
    /// landed after our last read, or one we thought lost), never the
    /// user's.
    written: [Vec<(u8, u8)>; 4],
}

impl Engine {
    /// `saved_original`: LED effects persisted by an earlier run that did not
    /// shut down cleanly; they are restored instead of whatever is on the
    /// device now.
    pub fn new(cfg: Config, now: Instant, saved_original: Option<Original>) -> Engine {
        Engine {
            cfg,
            connected: false,
            mode: Mode::Native,
            key_unit_online: None,
            battery: None,
            receiver_firmware: None,
            key_unit_firmware: None,
            next_heartbeat: now,
            next_online_poll: now,
            connected_at: None,
            next_battery_poll: now,
            last_input: None,
            idle_since: now,
            last_echo: None,
            heartbeats_sent: 0,
            lighting: None,
            original: saved_original,
            desired: None,
            steady: false,
            brightness: None,
            manage_brightness: false,
            unmanage_pending: false,
            level: None,
            manage_level: false,
            unmanage_level_pending: false,
            agent_active: false,
            stopped: false,
            next_light_write: now,
            mode_warned: false,
            firmware_warned: false,
            resumed_at: None,
            relight: true,
            keys: Default::default(),
            keys_read_at: None,
            wake: None,
            wake_open: false,
            left_behind: None,
            written: Default::default(),
        }
    }

    /// The on-device key table as last read; `None` slots are not read yet.
    pub fn key_table(&self) -> &Table {
        &self.keys
    }

    pub fn key_table_read_at(&self) -> Option<Instant> {
        self.keys_read_at
    }

    /// Read the key table again (it may have been changed by Ulanzi Studio
    /// on another computer).
    pub fn refresh_keys(&mut self) -> Vec<Action> {
        self.keys = Default::default();
        self.keys_read_at = None;
        self.key_reads()
    }

    /// Requests for the slots not read yet, while the key unit is online.
    fn key_reads(&self) -> Vec<Action> {
        if self.key_unit_online != Some(true) {
            return vec![];
        }
        (0..6u8)
            .filter(|&i| self.keys[i as usize].is_none())
            .filter_map(|i| keyconfig::read_request(i).ok())
            .map(|r| Action::Send(r.to_vec()))
            .collect()
    }

    /// Desired LED effects; applied on the next tick when possible.
    pub fn set_pattern(&mut self, p: Pattern) {
        self.desired = Some(p);
    }

    /// Keep lit LEDs on (work time 255) rather than using the unit's own
    /// work time.
    pub fn set_steady(&mut self, steady: bool) {
        self.steady = steady;
    }

    /// LED brightness of the desired state (`None`: the keypad's own), and
    /// whether brightness is managed at all (some state sets one).
    pub fn set_brightness(&mut self, brightness: Option<u8>, managed: bool) {
        self.brightness = brightness;
        if managed {
            self.manage_brightness = true;
            self.unmanage_pending = false;
        } else if self.manage_brightness {
            self.unmanage_pending = true;
        }
    }

    /// Breathing speed of the desired state (`None`: the keypad's own), and
    /// whether speed is managed at all (some state sets one).
    pub fn set_speed(&mut self, speed: Option<u8>, managed: bool) {
        self.level = speed.map(crate::lights::breathe_level);
        if managed {
            self.manage_level = true;
            self.unmanage_level_pending = false;
        } else if self.manage_level {
            self.unmanage_level_pending = true;
        }
    }

    /// Stop driving the LEDs: go back to the user's original effects.
    pub fn clear_pattern(&mut self) {
        self.desired = None;
        self.steady = false;
        self.brightness = None;
        self.level = None;
    }

    /// Breathing level to write to keys 2, 3 and the knob: the state's own
    /// while a pattern is shown, else the keypad's own, kept in key 1's
    /// record (key 1 does not show in Active mode, and agentally never
    /// writes its level), so any computer can put it back. `None`: leave
    /// them alone.
    fn led_level(&self, cur: &Lighting) -> Option<u8> {
        self.manage_level.then(|| {
            self.desired
                .and(self.level)
                .unwrap_or(cur.lights[0].breathe_level)
        })
    }

    /// Per-LED brightness to write: the state's own while a pattern is
    /// shown, else the keypad's own. The record's overall brightness holds
    /// the keypad's own (`agentally device set brightness` writes both), and
    /// only the per-LED values show in Active mode, so it survives our
    /// writes and any computer can restore it. `None`: leave them alone.
    fn led_brightness(&self, cur: &Lighting) -> Option<u8> {
        self.manage_brightness.then(|| {
            self.desired
                .and(self.brightness)
                .unwrap_or(cur.brightness)
                .min(agentally_api::BRIGHTNESS_MAX)
        })
    }

    pub fn set_untested_firmware(&mut self, allow: bool) {
        self.cfg.untested_firmware = allow;
    }

    /// Whether the key unit's firmware is one we tested; `None` until read.
    pub fn firmware_tested(&self) -> Option<bool> {
        self.key_unit_firmware
            .as_deref()
            .map(|v| agentally_api::TESTED_FIRMWARE.contains(&v))
    }

    /// LED writes are allowed on tested firmware, or on any (even unread)
    /// firmware when `untested_firmware` is set.
    fn leds_allowed(&self) -> bool {
        self.cfg.untested_firmware || self.firmware_tested() == Some(true)
    }

    pub fn set_idle_handoff(&mut self, d: Option<Duration>) {
        self.cfg.idle_handoff = d;
    }

    /// Whether any agent session is in a state other than idle. Blocks the
    /// idle handoff and wakes vendor mode on the next tick.
    pub fn set_agent_active(&mut self, active: bool) {
        self.agent_active = active;
    }

    /// Receiver opened: take control and ask for versions and presence.
    pub fn on_connect(&mut self, now: Instant) -> Vec<Action> {
        self.connected = true;
        self.key_unit_online = None;
        self.receiver_firmware = None;
        self.key_unit_firmware = None;
        self.firmware_warned = false;
        self.last_echo = None;
        let mut out = vec![Action::Send(settings::DONGLE_VERSION_REQUEST.to_vec())];
        out.extend(self.enter_vendor(now));
        self.next_online_poll = now; // poll on the first tick
        self.connected_at = Some(now);
        out
    }

    /// Receiver vanished or an I/O error closed it.
    pub fn on_disconnect(&mut self) -> Vec<Action> {
        if !self.connected {
            return vec![];
        }
        self.connected = false;
        self.key_unit_online = None;
        if let Some(l) = self.lighting.take() {
            self.left_behind = Some((l.lights.map(|x| x.kind), l.lights.map(|x| x.work_time)));
        }
        // Another receiver or unit may come next.
        self.keys = Default::default();
        self.keys_read_at = None;
        self.wake = None;
        vec![self.device_event_inner(None)]
    }

    /// Daemon stopping: hand control back so the keys keep working natively.
    pub fn on_shutdown(&mut self) -> Vec<Action> {
        if !self.connected || self.stopped {
            return vec![];
        }
        self.stopped = true;
        let was_vendor = self.mode == Mode::Vendor;
        let mut out = vec![];
        let leds_allowed = self.leds_allowed();
        if !leds_allowed && self.original.is_some() {
            // Untested firmware: we wrote nothing; keep any saved original
            // for a later run that is allowed to restore it.
            out.push(Action::Log(
                "untested key unit firmware: leaving LEDs as they are".into(),
            ));
        }
        if let (true, Some(orig), Some(cur)) = (leds_allowed, self.original, self.lighting.clone())
        {
            let mut want = cur.clone();
            for (i, l) in want.lights.iter_mut().enumerate() {
                l.kind = orig.kinds[i];
                if let Some(w) = orig.work_times {
                    l.work_time = w[i];
                }
                // Back to the keypad's own brightness.
                if self.manage_brightness {
                    l.always_on_brightness = cur.brightness.min(agentally_api::BRIGHTNESS_MAX);
                    l.breathe_brightness = l.always_on_brightness;
                }
                // And its own breathing level, kept in key 1's.
                if self.manage_level {
                    l.breathe_level = cur.lights[0].breathe_level;
                }
            }
            if want != cur {
                if let Ok(mut writes) = settings::lighting_writes(&want, &cur) {
                    marker_last(&mut writes);
                    out.extend(writes.into_iter().map(Action::Send));
                    out.push(Action::Log(format!("restored LED effects {orig:?}")));
                }
            }
            out.push(Action::SaveOriginal(None));
        }
        if was_vendor {
            self.mode = Mode::Native;
            out.push(Action::Send(status::software_online(false).to_vec()));
            out.push(Action::Log("handing control back to firmware".into()));
        }
        out
    }

    /// A batch of reports from the standard HID interface (empty when the
    /// content is unknown).
    pub fn on_native_reports(&mut self, reports: &[Vec<u8>], now: Instant) -> Vec<Action> {
        let mut out = vec![];
        // The release of a wake press may come natively, before or after
        // vendor mode is back.
        if let Some((b, _)) = self.wake {
            if reports.iter().any(|r| native::is_release(r)) {
                self.wake = None;
                out.push(Action::Log(format!(
                    "wake press of {b:?} released (native report)"
                )));
                self.last_input = Some(now);
                self.idle_since = now;
                out.push(Action::Emit(Event::Button {
                    button: b,
                    pressed: false,
                }));
                if self.mode == Mode::Vendor {
                    return out;
                }
            }
        }
        match self.mode {
            Mode::Native => {
                out.push(Action::Log(
                    "input while handed back: resuming vendor mode".into(),
                ));
                out.extend(self.enter_vendor(now));
                self.wake_open = true;
                out.extend(self.wake_press(reports, now));
                out
            }
            Mode::Vendor
                if self
                    .resumed_at
                    .is_some_and(|t| now.duration_since(t) < RESUME_GRACE) =>
            {
                out.extend(self.wake_press(reports, now));
                out
            }
            // Vendor mode should silence interface 2; if it does not, the
            // firmware fell back (watchdog, unit reboot). Re-assert.
            Mode::Vendor => vec![
                Action::Log("native report in vendor mode: re-sending host-online".into()),
                Action::Send(status::software_online(true).to_vec()),
                Action::Send(status::HEARTBEAT.to_vec()),
            ],
        }
    }

    /// Count the wake press as a gesture once the key table tells which
    /// control sent it.
    fn wake_press(&mut self, reports: &[Vec<u8>], now: Instant) -> Vec<Action> {
        if !self.wake_open {
            return vec![];
        }
        let Some(w) = native::wake(&self.keys, reports) else {
            return vec![];
        };
        self.wake_open = false;
        self.last_input = Some(now);
        self.idle_since = now;
        let mut out = vec![
            Action::Log(format!("wake press is {:?}", w.button)),
            Action::Emit(Event::Button {
                button: w.button,
                pressed: true,
            }),
        ];
        if w.released {
            out.push(Action::Emit(Event::Button {
                button: w.button,
                pressed: false,
            }));
        } else {
            self.wake = Some((w.button, now));
        }
        out
    }

    pub fn tick(&mut self, now: Instant) -> Vec<Action> {
        let mut out = vec![];
        if !self.connected {
            return out;
        }
        if self.stopped {
            return out;
        }
        if self.mode == Mode::Native && self.agent_active {
            out.push(Action::Log(
                "agent active while handed back: resuming vendor mode".into(),
            ));
            out.extend(self.enter_vendor(now));
        }
        if self.mode == Mode::Vendor {
            if self.agent_active {
                // The idle clock starts when the agents go quiet.
                self.idle_since = now;
            }
            if let Some(idle) = self.cfg.idle_handoff {
                if now.duration_since(self.idle_since) >= idle {
                    self.mode = Mode::Native;
                    out.push(Action::Send(status::software_online(false).to_vec()));
                    out.push(Action::Log(format!(
                        "no input for {} s: handing control back",
                        idle.as_secs()
                    )));
                    out.push(self.device_event());
                    return out;
                }
            }
            if now >= self.next_heartbeat {
                out.push(Action::Send(status::HEARTBEAT.to_vec()));
                self.heartbeats_sent += 1;
                self.next_heartbeat = now + self.cfg.heartbeat_interval;
            }
        }
        if now >= self.next_online_poll {
            out.push(Action::Send(status::ONLINE_REQUEST.to_vec()));
            self.next_online_poll = now
                + if self.settling(now) {
                    SETTLE_POLL
                } else {
                    self.cfg.online_poll
                };
            // A version query sent while the receiver was still settling can
            // go unanswered; retry with the presence poll until we have one.
            if self.receiver_firmware.is_none() {
                out.push(Action::Send(settings::DONGLE_VERSION_REQUEST.to_vec()));
            }
            if self.key_unit_online == Some(true) && self.key_unit_firmware.is_none() {
                out.push(Action::Send(settings::FIRMWARE_VERSION_REQUEST.to_vec()));
            }
            if self.key_unit_online == Some(true) && self.lighting.is_none() {
                out.push(Action::Send(settings::LIGHTING_REQUEST.to_vec()));
            }
            // Retry slots whose reply was lost.
            out.extend(self.key_reads());
        }
        if let Some((b, since)) = self.wake {
            if now.duration_since(since) >= WAKE_HOLD_LIMIT {
                self.wake = None;
                out.push(Action::Log(format!(
                    "no release for the wake press of {b:?}: releasing it"
                )));
                out.push(Action::Emit(Event::Button {
                    button: b,
                    pressed: false,
                }));
            }
        }
        if self.key_unit_online == Some(true) && now >= self.next_battery_poll {
            out.push(Action::Send(status::BATTERY_REQUEST.to_vec()));
            // Re-read lighting on the same slow cadence to catch drift.
            out.push(Action::Send(settings::LIGHTING_REQUEST.to_vec()));
            self.next_battery_poll = now + self.cfg.battery_poll;
        }
        if self.mode == Mode::Vendor
            && self.key_unit_online == Some(true)
            && now >= self.next_light_write
        {
            out.extend(self.light_writes(now));
        }
        out
    }

    pub fn on_frame(&mut self, f: &[u8], now: Instant) -> Vec<Action> {
        let mut out = vec![];
        if f.len() >= 5 && f[..5] == status::HEARTBEAT {
            self.last_echo = Some(now);
        } else if let Some(ev) = VendorKeyEvent::decode(f) {
            self.last_input = Some(now);
            self.idle_since = now;
            if self.key_unit_online != Some(true) {
                // A key event proves the unit is up even before the next poll.
                self.key_unit_online = Some(true);
                out.push(self.device_event());
            }
            let event = match ev.control {
                Control::KnobRight => Event::Knob { delta: 1 },
                Control::KnobLeft => Event::Knob { delta: -1 },
                c => Event::Button {
                    button: match c {
                        Control::Key1 => Button::Key1,
                        Control::Key2 => Button::Key2,
                        Control::Key3 => Button::Key3,
                        _ => Button::Knob,
                    },
                    pressed: ev.pressed,
                },
            };
            // A control held since its native wake press is already down.
            if let (Some((b, _)), Event::Button { button, pressed }) = (self.wake, &event) {
                if b == *button {
                    if *pressed {
                        return out;
                    }
                    self.wake = None;
                    out.push(Action::Log(format!(
                        "wake press of {b:?} released (vendor event)"
                    )));
                }
            }
            out.push(Action::Emit(event));
        } else if status::is_online_reply(f) {
            if let Ok(online) = status::parse_online(f) {
                if self.key_unit_online != Some(online) {
                    self.key_unit_online = Some(online);
                    out.push(self.device_event());
                    if online {
                        self.relight = true;
                        out.extend(self.key_reads());
                        out.push(Action::Send(settings::LIGHTING_REQUEST.to_vec()));
                        out.push(Action::Send(settings::FIRMWARE_VERSION_REQUEST.to_vec()));
                        out.push(Action::Send(status::BATTERY_REQUEST.to_vec()));
                        self.next_battery_poll = now + self.cfg.battery_poll;
                    }
                }
            }
        } else if status::is_battery_reply(f) {
            if let Ok(b) = status::parse_battery(f) {
                out.extend(self.update_battery(Battery {
                    millivolts: b.millivolts,
                    percent: b.percent,
                    charging: b.charging,
                }));
            }
        } else if status::is_battery_notice(f) {
            if let Ok(b) = status::parse_battery_notice(f) {
                // The notice carries no charging flag; keep the last polled one.
                let charging = self.battery.and_then(|x| x.charging);
                out.extend(self.update_battery(Battery {
                    millivolts: b.millivolts,
                    percent: b.percent,
                    charging,
                }));
            }
        } else if settings::is_lighting_reply(f) {
            if let Ok(l) = settings::parse_lighting(f) {
                let kinds = [
                    l.lights[0].kind,
                    l.lights[1].kind,
                    l.lights[2].kind,
                    l.lights[3].kind,
                ];
                let work = [
                    l.lights[0].work_time,
                    l.lights[1].work_time,
                    l.lights[2].work_time,
                    l.lights[3].work_time,
                ];
                // First read after a reconnect: an LED that differs from what
                // we left, with a value we never wrote, was changed elsewhere
                // (Ulanzi Studio on another computer). Adopt it, field by
                // field, as the setting to restore on exit; keep the rest.
                let left = self.left_behind.take();
                // A marked record shows a pattern of agentally's, ours or that
                // of another computer this receiver was on. The marker holds
                // the original; nothing else in the record is the user's. Only
                // the first read after connecting can bring news.
                let marked = Original::from_marker(work[0]).filter(|_| self.lighting.is_none());
                let adopted = match (left, self.original) {
                    (Some(left), Some(o)) if marked.is_none() => {
                        self.changed_elsewhere(left, kinds, work, o)
                    }
                    _ => None,
                };
                if let Some(o) = adopted {
                    out.push(Action::Log(format!(
                        "LED settings changed while away (Ulanzi Studio?): restoring {:?} on exit",
                        o.kinds
                    )));
                }
                let updated = match self.original {
                    _ if adopted.is_some() => adopted,
                    own if marked.is_some() => {
                        let work_times = own
                            .and_then(|o| o.work_times)
                            .or(Original::FACTORY.work_times);
                        marked
                            .map(|kinds| Original { kinds, work_times })
                            .filter(|o| own != Some(*o))
                    }
                    // Left by an agentally version without markers.
                    None if work.contains(&WORK_TIME_STEADY) => Some(Original::FACTORY),
                    None => Some(Original {
                        kinds,
                        work_times: Some(work),
                    }),
                    Some(o) if o.work_times.is_none() => Some(Original {
                        work_times: Some(work),
                        ..o
                    }),
                    Some(_) => None,
                };
                if let Some(o) = updated {
                    self.original = Some(o);
                    out.push(Action::SaveOriginal(Some(o)));
                }
                self.lighting = Some(l);
            }
        } else if settings::is_dongle_version_reply(f) {
            if let Ok(v) = settings::parse_version(f) {
                self.receiver_firmware = Some(format!("{}.{}.{}", v.0, v.1, v.2));
                out.push(Action::Log(format!(
                    "receiver firmware {}.{}.{}",
                    v.0, v.1, v.2
                )));
            }
        } else if settings::is_firmware_version_reply(f) {
            if let Ok(v) = settings::parse_version(f) {
                self.key_unit_firmware = Some(format!("{}.{}.{}", v.0, v.1, v.2));
                out.push(Action::Log(format!(
                    "key unit firmware {}.{}.{}",
                    v.0, v.1, v.2
                )));
            }
        } else if let Some(i) =
            (0..6u8).find(|&i| keyconfig::matches(f, keyconfig::ACCESS_READ_REPLY, i))
        {
            if let Ok(r) = keyconfig::parse_read_reply(f) {
                self.keys[i as usize] = Some(r.entries);
                if self.keys.iter().all(Option::is_some) && self.keys_read_at.is_none() {
                    self.keys_read_at = Some(now);
                    let names: Vec<String> = self
                        .keys
                        .iter()
                        .map(|e| native::describe(e.as_deref().unwrap_or(&[])))
                        .collect();
                    out.push(Action::Log(format!(
                        "device key table (fallback): {}",
                        names.join(" | ")
                    )));
                }
            }
        } else if let Some((kind, value)) = settings::parse_state_notice(f) {
            out.push(Action::Log(format!("state notice 0x{kind:02x} = {value}")));
            // Standby or link change: re-check presence now instead of in 5 s.
            self.next_online_poll = now;
        }
        out
    }

    /// Just connected and still missing what the LEDs need. A receiver that
    /// has just been powered (plugged in, or a KVM switch) leaves the first
    /// requests unanswered; the normal poll would cost seconds of dark keys.
    fn settling(&self, now: Instant) -> bool {
        self.connected_at
            .is_some_and(|t| now.duration_since(t) < SETTLE_LIMIT)
            && (self.receiver_firmware.is_none()
                || self.key_unit_online != Some(true)
                || self.key_unit_firmware.is_none()
                || self.lighting.is_none())
    }

    /// The original with each LED field that changed while away, if any.
    /// A read value counts only if it differs from what we left there and
    /// is not something this run wrote; steady work time (ours) never counts.
    fn changed_elsewhere(
        &self,
        left: ([u8; 4], [u8; 4]),
        kinds: [u8; 4],
        work: [u8; 4],
        o: Original,
    ) -> Option<Original> {
        let mut next = o;
        let mut next_work = o.work_times.unwrap_or(work);
        let mut any = false;
        for i in 0..4 {
            let ours = self.written[i].contains(&(kinds[i], work[i]));
            if ours || (kinds[i], work[i]) == (left.0[i], left.1[i]) {
                continue;
            }
            if kinds[i] != left.0[i] && kinds[i] != next.kinds[i] {
                next.kinds[i] = kinds[i];
                any = true;
            }
            if work[i] != left.1[i] && work[i] != WORK_TIME_STEADY && work[i] != next_work[i] {
                next_work[i] = work[i];
                any = true;
            }
        }
        next.work_times = Some(next_work);
        any.then_some(next)
    }

    fn light_writes(&mut self, now: Instant) -> Vec<Action> {
        let Some(cur) = self.lighting.clone() else {
            return vec![];
        };
        let Some(want) = self.desired.or(self.original.map(|o| o.kinds)) else {
            return vec![];
        };
        match self.firmware_tested() {
            _ if self.cfg.untested_firmware => {}
            // Version not read yet (it is asked for when the unit comes online).
            None => return vec![],
            Some(false) => {
                if !self.firmware_warned {
                    self.firmware_warned = true;
                    return vec![Action::Log(format!(
                        "key unit firmware {} is untested (tested: {}); leaving LEDs alone (device.untested_firmware = true to drive them)",
                        self.key_unit_firmware.as_deref().unwrap_or("?"),
                        agentally_api::TESTED_FIRMWARE.join(", ")
                    ))];
                }
                return vec![];
            }
            _ => {}
        }
        if cur.mode != 2 {
            if !self.mode_warned {
                self.mode_warned = true;
                return vec![Action::Log(format!(
                    "lighting mode is {} (not Active); leaving LEDs alone",
                    cur.mode
                ))];
            }
            return vec![];
        }
        self.mode_warned = false;
        let mut next = cur.clone();
        let own_work = self.original.and_then(|o| o.work_times);
        let marker = self
            .original
            .filter(|_| self.desired.is_some())
            .and_then(|o| o.marker());
        for (i, l) in next.lights.iter_mut().enumerate() {
            l.kind = want[i];
            l.work_time = if self.steady && self.desired.is_some() && want[i] != OFF {
                WORK_TIME_STEADY
            } else {
                own_work.map_or(l.work_time, |w| w[i])
            };
        }
        if let Some(m) = marker {
            next.lights[0].work_time = m;
        }
        if let Some(b) = self.led_brightness(&cur) {
            for l in &mut next.lights {
                l.always_on_brightness = b;
                l.breathe_brightness = b;
            }
        }
        if std::mem::take(&mut self.unmanage_pending) {
            // This write puts the keypad's own brightness back.
            self.manage_brightness = false;
        }
        if let Some(v) = self.led_level(&cur) {
            for l in &mut next.lights[1..] {
                l.breathe_level = v;
            }
        }
        if std::mem::take(&mut self.unmanage_level_pending) {
            // This write puts the keypad's own level back.
            self.manage_level = false;
        }
        let relight = std::mem::take(&mut self.relight) && self.desired.is_some();
        if next == cur && !relight {
            return vec![];
        }
        match settings::lighting_writes(&next, &cur) {
            Ok(mut writes) => {
                if marker.is_none() {
                    marker_last(&mut writes);
                }
                // The firmware relights an LED only on an effect write. A lit
                // LED whose effect stays the same but whose work time changes
                // (idle's dimmed knob becoming steady) needs its effect
                // written again, after the work time, or it stays dark.
                for (i, (n, c)) in next.lights.iter().zip(cur.lights.iter()).enumerate() {
                    let dimmed = n.always_on_brightness != c.always_on_brightness
                        || n.breathe_brightness != c.breathe_brightness
                        || n.breathe_level != c.breathe_level;
                    if n.kind != OFF
                        && n.kind == c.kind
                        && (relight || n.work_time != c.work_time || dimmed)
                    {
                        writes.push(settings::lighting_write_frame(&next, 0x04, i as u8));
                    }
                }
                for (i, l) in next.lights.iter().enumerate() {
                    if !self.written[i].contains(&(l.kind, l.work_time)) {
                        self.written[i].push((l.kind, l.work_time));
                    }
                }
                self.lighting = Some(next);
                self.next_light_write = now + LIGHT_WRITE_SPACING;
                writes.into_iter().map(Action::Send).collect()
            }
            Err(e) => vec![Action::Log(format!("lighting write refused: {e}"))],
        }
    }

    fn enter_vendor(&mut self, now: Instant) -> Vec<Action> {
        self.resumed_at = Some(now);
        // Set again by the caller when native input caused the resume.
        self.wake_open = false;
        self.relight = true;
        self.mode = Mode::Vendor;
        self.idle_since = now;
        self.heartbeats_sent += 1;
        self.next_heartbeat = now + self.cfg.heartbeat_interval;
        vec![
            Action::Send(status::software_online(true).to_vec()),
            Action::Send(status::HEARTBEAT.to_vec()),
            self.device_event(),
        ]
    }

    fn update_battery(&mut self, b: Battery) -> Vec<Action> {
        let prev = self.battery.replace(b);
        // Voltage moves every notice; only level and charging are news.
        match prev {
            Some(p) if p.percent == b.percent && p.charging == b.charging => vec![],
            _ => vec![Action::Emit(Event::Battery { battery: b })],
        }
    }

    fn device_event(&self) -> Action {
        self.device_event_inner(Some(self.mode))
    }

    fn device_event_inner(&self, mode: Option<Mode>) -> Action {
        Action::Emit(Event::Device {
            connected: self.connected,
            key_unit_online: self.key_unit_online,
            mode: if self.connected { mode } else { None },
        })
    }

    // Read-only accessors for the status snapshot.
    pub fn connected(&self) -> bool {
        self.connected
    }
    pub fn mode(&self) -> Option<Mode> {
        self.connected.then_some(self.mode)
    }
    pub fn key_unit_online(&self) -> Option<bool> {
        self.key_unit_online
    }
    pub fn battery(&self) -> Option<Battery> {
        self.battery
    }
    pub fn receiver_firmware(&self) -> Option<&str> {
        self.receiver_firmware.as_deref()
    }
    pub fn key_unit_firmware(&self) -> Option<&str> {
        self.key_unit_firmware.as_deref()
    }
    pub fn heartbeats_sent(&self) -> u64 {
        self.heartbeats_sent
    }
    pub fn last_echo(&self) -> Option<Instant> {
        self.last_echo
    }
    pub fn last_input(&self) -> Option<Instant> {
        self.last_input
    }
    pub fn lights(&self) -> Option<Pattern> {
        self.lighting.as_ref().map(|l| {
            [
                l.lights[0].kind,
                l.lights[1].kind,
                l.lights[2].kind,
                l.lights[3].kind,
            ]
        })
    }
    /// The lighting record as last read or written.
    pub fn lighting(&self) -> Option<&Lighting> {
        self.lighting.as_ref()
    }

    /// Write the effect of every lit LED again at the next tick, even if the
    /// record already holds it (`agentally fix-lights`).
    pub fn relight_now(&mut self, now: Instant) {
        self.relight = true;
        self.next_light_write = now;
    }

    /// Whether settings may be written: tested firmware, or
    /// `device.untested_firmware`.
    pub fn writes_allowed(&self) -> bool {
        self.leds_allowed()
    }

    /// Change the lighting record's mode or brightness (`agentally device
    /// set`): the writes for it, sent at once. The record here is updated so
    /// the effect writes that follow carry the change; leaving the mode
    /// Active stops them, returning to Active writes the effects again.
    pub fn change_lighting(
        &mut self,
        change: impl FnOnce(&mut Lighting),
        now: Instant,
    ) -> Result<Vec<Vec<u8>>, String> {
        let cur = self
            .lighting
            .clone()
            .ok_or("the lighting record has not been read yet")?;
        let mut next = cur.clone();
        change(&mut next);
        let writes = settings::lighting_writes(&next, &cur)
            .map_err(|e| format!("lighting write refused: {e}"))?;
        if next.mode == 2 && cur.mode != 2 {
            self.relight_now(now);
        }
        self.lighting = Some(next);
        Ok(writes)
    }

    pub fn lighting_mode(&self) -> Option<u8> {
        self.lighting.as_ref().map(|l| l.mode)
    }
}

/// Presence poll interval while settling, and for how long at most.
const SETTLE_POLL: Duration = Duration::from_millis(500);
const SETTLE_LIMIT: Duration = Duration::from_secs(10);

/// `lighting_writes` starts with key 1's work time, so the marker goes out
/// before any of the pattern. When it is removed it must go last instead: an
/// unmarked pattern would pass for the user's settings if the receiver is
/// switched away in between.
fn marker_last(writes: &mut [Vec<u8>]) {
    if writes.first().is_some_and(|f| f[4] == 0x08 && f[5] == 0) {
        writes.rotate_left(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sends(actions: &[Action]) -> Vec<Vec<u8>> {
        actions
            .iter()
            .filter_map(|a| match a {
                Action::Send(b) => Some(b.clone()),
                _ => None,
            })
            .collect()
    }

    fn emits(actions: &[Action]) -> Vec<Event> {
        actions
            .iter()
            .filter_map(|a| match a {
                Action::Emit(e) => Some(e.clone()),
                _ => None,
            })
            .collect()
    }

    fn engine(idle: Option<u64>) -> (Engine, Instant) {
        let t0 = Instant::now();
        let cfg = Config {
            idle_handoff: idle.map(Duration::from_secs),
            ..Config::default()
        };
        (Engine::new(cfg, t0, None), t0)
    }

    const ONLINE_ON: [u8; 5] = [0x06, 0x03, 0x0A, 0x11, 0x01];
    const ONLINE_OFF: [u8; 5] = [0x06, 0x03, 0x0A, 0x11, 0x00];
    /// Key-unit version reply for 4.6.3 (fixtures/2026-12-08-readonly-queries.txt).
    const FW_TESTED: [u8; 13] = [
        0x81, 0x04, 0x04, 0x11, 0x41, 0, 0, 0x28, 0x28, 0x01, 0x04, 0x06, 0x03,
    ];

    #[test]
    fn connect_takes_control_and_heartbeats_on_schedule() {
        let (mut e, t0) = engine(None);
        let a = e.on_connect(t0);
        let s = sends(&a);
        assert!(s.contains(&status::software_online(true).to_vec()));
        assert!(s.contains(&status::HEARTBEAT.to_vec()));
        assert_eq!(e.mode(), Some(Mode::Vendor));
        // First tick polls presence (and retries the unanswered receiver
        // version query) but does not heartbeat again yet.
        let s = sends(&e.tick(t0 + Duration::from_millis(10)));
        assert_eq!(
            s,
            vec![
                status::ONLINE_REQUEST.to_vec(),
                settings::DONGLE_VERSION_REQUEST.to_vec()
            ]
        );
        let s = sends(&e.tick(t0 + Duration::from_millis(400)));
        assert!(s.is_empty());
        // Nothing answered yet, so the presence poll repeats too.
        let s = sends(&e.tick(t0 + Duration::from_millis(810)));
        assert_eq!(
            s.iter().filter(|f| f[..] == status::HEARTBEAT[..]).count(),
            1
        );
    }

    #[test]
    fn vendor_events_become_button_and_knob_events() {
        let (mut e, t0) = engine(None);
        e.on_connect(t0);
        let ev = emits(&e.on_frame(&[0x8B, 0x10, 0x6F, 0x01, 0x00], t0));
        // First event also reports the unit online.
        assert_eq!(ev.len(), 2);
        assert_eq!(
            ev[1],
            Event::Button {
                button: Button::Key1,
                pressed: true
            }
        );
        assert_eq!(
            emits(&e.on_frame(&[0x8B, 0x10, 0x73, 0x01, 0x05], t0)),
            vec![Event::Knob { delta: -1 }]
        );
        assert_eq!(
            emits(&e.on_frame(&[0x8B, 0x10, 0x6E, 0x00, 0x03], t0)),
            vec![Event::Button {
                button: Button::Knob,
                pressed: false
            }]
        );
    }

    #[test]
    fn idle_handoff_then_resume_on_native_input() {
        let (mut e, t0) = engine(Some(300));
        e.on_connect(t0);
        e.on_frame(
            &[0x8B, 0x10, 0x6F, 0x01, 0x00],
            t0 + Duration::from_secs(10),
        );
        // 299 s after the last input: still vendor.
        e.tick(t0 + Duration::from_secs(309));
        assert_eq!(e.mode(), Some(Mode::Vendor));
        let a = e.tick(t0 + Duration::from_secs(310));
        assert_eq!(sends(&a), vec![status::software_online(false).to_vec()]);
        assert_eq!(e.mode(), Some(Mode::Native));
        // No heartbeats while handed back.
        let s = sends(&e.tick(t0 + Duration::from_secs(400)));
        assert!(!s.contains(&status::HEARTBEAT.to_vec()));
        let a = e.on_native_reports(&[], t0 + Duration::from_secs(401));
        assert!(sends(&a).contains(&status::HEARTBEAT.to_vec()));
        assert_eq!(e.mode(), Some(Mode::Vendor));
    }

    #[test]
    fn active_agent_blocks_handoff_and_wakes_vendor_mode() {
        let (mut e, t0) = engine(Some(300));
        e.on_connect(t0);
        e.set_agent_active(true);
        e.tick(t0 + Duration::from_secs(1000));
        assert_eq!(e.mode(), Some(Mode::Vendor));
        e.set_agent_active(false);
        e.tick(t0 + Duration::from_secs(1299));
        assert_eq!(e.mode(), Some(Mode::Vendor));
        e.tick(t0 + Duration::from_secs(1300));
        assert_eq!(e.mode(), Some(Mode::Native));
        e.set_agent_active(true);
        let a = e.tick(t0 + Duration::from_secs(1400));
        assert!(sends(&a).contains(&status::software_online(true).to_vec()));
        assert_eq!(e.mode(), Some(Mode::Vendor));
    }

    #[test]
    fn shutdown_while_handed_back_still_restores_leds() {
        let (mut e, t0) = engine(Some(300));
        e.on_connect(t0);
        e.on_frame(&ONLINE_ON, t0);
        e.on_frame(&FW_TESTED, t0);
        e.on_frame(&LIGHTING, t0);
        e.set_pattern([0, 2, 2, 2]);
        e.tick(t0 + Duration::from_millis(1));
        e.tick(t0 + Duration::from_secs(400)); // idle handoff
        assert_eq!(e.mode(), Some(Mode::Native));
        let a = e.on_shutdown();
        assert!(sends(&a).iter().any(|f| f[..4] == [0x01, 0x0B, 0x88, 0x04]));
        assert!(!sends(&a).contains(&status::software_online(false).to_vec()));
        assert!(a.contains(&Action::SaveOriginal(None)));
        assert!(e.on_shutdown().is_empty());
    }

    #[test]
    fn presence_changes_are_reported_once() {
        let (mut e, t0) = engine(None);
        e.on_connect(t0);
        let a = e.on_frame(&ONLINE_ON, t0);
        e.on_frame(&FW_TESTED, t0);
        assert_eq!(emits(&a).len(), 1);
        assert!(sends(&a).contains(&status::BATTERY_REQUEST.to_vec()));
        assert!(emits(&e.on_frame(&ONLINE_ON, t0)).is_empty());
        let ev = emits(&e.on_frame(&ONLINE_OFF, t0));
        assert_eq!(
            ev,
            vec![Event::Device {
                connected: true,
                key_unit_online: Some(false),
                mode: Some(Mode::Vendor)
            }]
        );
    }

    #[test]
    fn battery_emits_on_level_or_charging_change_only() {
        let (mut e, t0) = engine(None);
        e.on_connect(t0);
        // Polled reply from our unit: 4105 mV, 100 %, charging.
        let reply = [
            0x81, 0x01, 0x02, 0x11, 0x09, 0x10, 0x64, 0x00, 0xDE, 0x01, 0x01,
        ];
        let ev = emits(&e.on_frame(&reply, t0));
        assert_eq!(
            ev,
            vec![Event::Battery {
                battery: Battery {
                    millivolts: 4105,
                    percent: Some(100),
                    charging: Some(true)
                }
            }]
        );
        // Notice with a new voltage but the same level: silent, charging kept.
        let notice = [0x0B, 0x7B, 0x0F, 0x10, 0x18, 0x64, 0xCB, 0x01];
        assert!(emits(&e.on_frame(&notice, t0)).is_empty());
        assert_eq!(e.battery().unwrap().millivolts, 4111);
        assert_eq!(e.battery().unwrap().charging, Some(true));
    }

    /// Lighting GET reply from our unit (Phase 0): mode 2, brightness 7,
    /// effects [breathe, breathe, breathe, solid].
    const LIGHTING: [u8; 28] = [
        0x81, 0x0B, 0x88, 0x11, 0, 0, 2, 7, 2, 10, 2, 7, 7, 2, 10, 2, 7, 7, 2, 10, 2, 7, 7, 1, 10,
        2, 7, 7,
    ];

    fn online_with_lighting(lighting: &[u8]) -> (Engine, Instant, Vec<Action>) {
        let (mut e, t0) = engine(None);
        e.on_connect(t0);
        e.on_frame(&ONLINE_ON, t0);
        e.on_frame(&FW_TESTED, t0);
        let a = e.on_frame(lighting, t0);
        (e, t0, a)
    }

    #[test]
    fn writes_only_changed_led_effects_and_restores_on_shutdown() {
        let (mut e, t0, a) = online_with_lighting(&LIGHTING);
        assert!(a.contains(&Action::SaveOriginal(Some(Original {
            kinds: [2, 2, 2, 1],
            work_times: Some([10; 4])
        }))));
        e.set_pattern([0, 2, 2, 2]);
        let w = sends(&e.tick(t0 + Duration::from_millis(1)));
        let w: Vec<_> = w
            .into_iter()
            .filter(|f| f[..4] == [0x01, 0x0B, 0x88, 0x04])
            .collect();
        // Key 1 breathe→off and knob solid→breathe, then keys 2 and 3
        // rewritten unchanged because the unit just came online.
        assert_eq!(
            w.iter().map(|f| f[5]).collect::<Vec<_>>(),
            vec![0, 0, 3, 1, 2]
        );
        // The marker (original [2, 2, 2, 1]) goes out before the pattern.
        assert_eq!((w[0][4], w[0][5], w[0][9]), (0x08, 0, 239));
        assert_eq!((w[1][4], w[1][5], w[1][8]), (0x04, 0, 0));
        assert_eq!((w[2][4], w[2][5], w[2][8 + 15]), (0x04, 3, 2));
        assert_eq!(e.lights(), Some([0, 2, 2, 2]));
        // Same pattern again: nothing to write.
        let again = sends(&e.tick(t0 + Duration::from_secs(1)));
        assert!(again.iter().all(|f| f[..4] != [0x01, 0x0B, 0x88, 0x04]));
        let a = e.on_shutdown();
        let restore: Vec<_> = sends(&a)
            .into_iter()
            .filter(|f| f[..4] == [0x01, 0x0B, 0x88, 0x04])
            .collect();
        assert_eq!(restore.len(), 3);
        assert_eq!(
            (restore[2][4], restore[2][5], restore[2][9]),
            (0x08, 0, 10),
            "marker removed last"
        );
        assert!(a.contains(&Action::SaveOriginal(None)));
        assert_eq!(
            sends(&a).last().unwrap(),
            &status::software_online(false).to_vec()
        );
    }

    #[test]
    fn state_brightness_goes_to_the_leds_and_the_keypads_own_comes_back() {
        let (mut e, t0, _) = online_with_lighting(&LIGHTING);
        let own = e.lighting.clone().unwrap().brightness;
        let leds = |e: &Engine| -> Vec<(u8, u8)> {
            let l = e.lighting.clone().unwrap();
            l.lights
                .iter()
                .map(|x| (x.always_on_brightness, x.breathe_brightness))
                .collect()
        };
        let before = leds(&e);
        // Not managed: brightness is left alone.
        e.set_pattern([0, 2, 2, 2]);
        e.set_brightness(None, false);
        e.tick(t0 + Duration::from_millis(1));
        assert_eq!(leds(&e), before);
        // A state with its own brightness.
        e.set_pattern([0, 0, 0, 1]);
        e.set_brightness(Some(3), true);
        let w = sends(&e.tick(t0 + Duration::from_secs(1)));
        assert_eq!(leds(&e), vec![(3, 3); 4]);
        // The lit knob gets its effect written again after the change.
        assert!(w
            .iter()
            .any(|f| f.len() > 5 && f[..5] == [0x01, 0x0B, 0x88, 0x04, 0x04] && f[5] == 3));
        assert_eq!(e.lighting.clone().unwrap().brightness, own, "overall stays");
        // A state without: the keypad's own.
        e.set_pattern([0, 2, 2, 2]);
        e.set_brightness(None, true);
        e.tick(t0 + Duration::from_secs(2));
        assert_eq!(leds(&e), vec![(own, own); 4]);
        // Shutdown in a dimmed state restores the keypad's own.
        e.set_brightness(Some(15), true);
        e.tick(t0 + Duration::from_secs(3));
        assert_eq!(leds(&e), vec![(15, 15); 4]);
        let r: Vec<_> = sends(&e.on_shutdown())
            .into_iter()
            .filter(|f| f[..4] == [0x01, 0x0B, 0x88, 0x04] && (f[4] == 0x20 || f[4] == 0x40))
            .collect();
        assert_eq!(r.len(), 8, "solid and breathing for each LED");
    }

    #[test]
    fn dropping_brightness_from_the_config_restores_once() {
        let (mut e, t0, _) = online_with_lighting(&LIGHTING);
        let own = e.lighting.clone().unwrap().brightness;
        e.set_pattern([0, 0, 0, 1]);
        e.set_brightness(Some(2), true);
        e.tick(t0 + Duration::from_millis(1));
        e.set_brightness(None, false);
        e.tick(t0 + Duration::from_secs(1));
        let l = e.lighting.clone().unwrap();
        assert!(l.lights.iter().all(|x| x.always_on_brightness == own));
        // From now on left alone.
        assert!(!e.manage_brightness);
    }

    #[test]
    fn state_speed_goes_to_keys_2_3_and_knob_and_key_1_keeps_the_keypads_own() {
        let (mut e, t0, _) = online_with_lighting(&LIGHTING);
        let levels = |e: &Engine| e.lighting.clone().unwrap().lights.map(|x| x.breathe_level);
        let own = levels(&e)[0];
        let before = levels(&e);
        // Not managed: levels are left alone.
        e.set_pattern([0, 2, 2, 2]);
        e.set_speed(None, false);
        e.tick(t0 + Duration::from_millis(1));
        assert_eq!(levels(&e), before);
        // Fastest: level 0; key 1 keeps the keypad's own.
        e.set_pattern([0, 0, 0, 2]);
        e.set_speed(Some(6), true);
        let w = sends(&e.tick(t0 + Duration::from_secs(1)));
        assert_eq!(levels(&e), [own, 0, 0, 0]);
        assert!(w
            .iter()
            .any(|f| f.len() > 5 && f[..6] == [0x01, 0x0B, 0x88, 0x04, 0x10, 3]));
        assert!(!w
            .iter()
            .any(|f| f.len() > 5 && f[..6] == [0x01, 0x0B, 0x88, 0x04, 0x10, 0]));
        // The breathing knob gets its effect written again after the change.
        assert!(w
            .iter()
            .any(|f| f.len() > 5 && f[..6] == [0x01, 0x0B, 0x88, 0x04, 0x04, 3]));
        // A state without its own speed: the keypad's own.
        e.set_pattern([0, 2, 2, 2]);
        e.set_speed(None, true);
        e.tick(t0 + Duration::from_secs(2));
        assert_eq!(levels(&e), [own; 4]);
        // Slowest, then shutdown puts the keypad's own back.
        e.set_speed(Some(1), true);
        e.tick(t0 + Duration::from_secs(3));
        assert_eq!(levels(&e), [own, 5, 5, 5]);
        let r: Vec<_> = sends(&e.on_shutdown())
            .into_iter()
            .filter(|f| f[..5] == [0x01, 0x0B, 0x88, 0x04, 0x10])
            .collect();
        assert_eq!(r.len(), 3, "keys 2, 3 and the knob");
        assert!(r.iter().all(|f| (f[15], f[20], f[25]) == (own, own, own)));
    }

    #[test]
    fn dropping_speed_from_the_config_restores_once() {
        let (mut e, t0, _) = online_with_lighting(&LIGHTING);
        let own = e.lighting.clone().unwrap().lights[0].breathe_level;
        e.set_pattern([0, 0, 0, 2]);
        e.set_speed(Some(3), true);
        e.tick(t0 + Duration::from_millis(1));
        assert_eq!(e.lighting.clone().unwrap().lights[3].breathe_level, 3);
        e.set_speed(None, false);
        e.tick(t0 + Duration::from_secs(1));
        let l = e.lighting.clone().unwrap();
        assert!(l.lights.iter().all(|x| x.breathe_level == own));
        assert!(!e.manage_level);
    }

    #[test]
    fn active_agent_holds_lit_leds_steady_and_idle_uses_own_work_time() {
        let (mut e, t0, _) = online_with_lighting(&LIGHTING);
        e.set_agent_active(true);
        e.set_steady(true);
        e.set_pattern([0, 2, 2, 2]);
        e.tick(t0 + Duration::from_millis(1));
        let l = e.lighting.clone().unwrap();
        let work: Vec<u8> = l.lights.iter().map(|x| x.work_time).collect();
        assert_eq!(work, vec![239, 255, 255, 255]);
        // Work time is written before the effect, so the write restarts the LED.
        e.set_agent_active(false);
        e.set_steady(false);
        e.set_pattern([0, 0, 0, 1]);
        let w = sends(&e.tick(t0 + Duration::from_secs(1)));
        let w: Vec<_> = w
            .into_iter()
            .filter(|f| f[..4] == [0x01, 0x0B, 0x88, 0x04])
            .collect();
        assert!(w
            .iter()
            .all(|f| f[9] == 239 && f[14] == 10 && f[19] == 10 && f[24] == 10));
        assert_eq!(w.iter().filter(|f| f[4] == 0x08).count(), 3);
        // Shutdown restores effects and work times.
        e.set_agent_active(true);
        e.set_steady(true);
        e.set_pattern([0, 2, 2, 2]);
        e.tick(t0 + Duration::from_secs(2));
        let r: Vec<_> = sends(&e.on_shutdown())
            .into_iter()
            .filter(|f| f[..4] == [0x01, 0x0B, 0x88, 0x04])
            .collect();
        let last = r.last().unwrap();
        assert_eq!((last[8], last[13], last[18], last[23]), (2, 2, 2, 1));
        assert_eq!((last[9], last[14], last[19], last[24]), (10, 10, 10, 10));
    }

    #[test]
    fn dimmed_led_is_relit_when_it_becomes_steady() {
        let (mut e, t0, _) = online_with_lighting(&LIGHTING);
        // Idle: knob solid on the unit's own work time (it dims).
        e.set_pattern([0, 0, 0, 1]);
        e.tick(t0 + Duration::from_millis(1));
        // Listening: knob stays solid but goes steady; key 1 comes on.
        e.set_agent_active(true);
        e.set_steady(true);
        e.set_pattern([1, 0, 0, 1]);
        let w: Vec<_> = sends(&e.tick(t0 + Duration::from_secs(1)))
            .into_iter()
            .filter(|f| f[..4] == [0x01, 0x0B, 0x88, 0x04])
            .collect();
        let knob: Vec<u8> = w.iter().filter(|f| f[5] == 3).map(|f| f[4]).collect();
        // Work time first, then the effect again.
        assert_eq!(knob, vec![0x08, 0x04]);
        assert!(w
            .iter()
            .filter(|f| f[5] == 3)
            .all(|f| f[8 + 15] == 1 && f[9 + 15] == 255));
        let key1: Vec<u8> = w.iter().filter(|f| f[5] == 0).map(|f| f[4]).collect();
        assert_eq!(key1, vec![0x04], "key 1's work time stays the marker");
    }

    #[test]
    fn coming_online_rewrites_lit_leds_once() {
        let (mut e, t0, _) = online_with_lighting(&LIGHTING);
        // Pattern equal to the record except key 1: only key 1 differs, but
        // all lit LEDs are written because the unit just came online.
        e.set_pattern([0, 2, 2, 1]);
        let w: Vec<_> = sends(&e.tick(t0 + Duration::from_millis(1)))
            .into_iter()
            .filter(|f| f.starts_with(&[0x01, 0x0B, 0x88, 0x04, 0x04]))
            .map(|f| f[5])
            .collect();
        assert_eq!(w, vec![0, 1, 2, 3]);
        // Afterwards only changes are written.
        let again = sends(&e.tick(t0 + Duration::from_secs(1)));
        assert!(again.iter().all(|f| f[..4] != [0x01, 0x0B, 0x88, 0x04]));
    }

    #[test]
    fn legacy_saved_original_learns_work_times_from_device() {
        let t0 = Instant::now();
        let mut e = Engine::new(
            Config::default(),
            t0,
            Some(Original {
                kinds: [2, 2, 2, 1],
                work_times: None,
            }),
        );
        e.on_connect(t0);
        e.on_frame(&ONLINE_ON, t0);
        e.on_frame(&FW_TESTED, t0);
        let a = e.on_frame(&LIGHTING, t0);
        assert!(a.contains(&Action::SaveOriginal(Some(Original {
            kinds: [2, 2, 2, 1],
            work_times: Some([10; 4])
        }))));
    }

    #[test]
    fn leaves_leds_alone_outside_active_mode() {
        let mut always_on = LIGHTING;
        always_on[6] = 1;
        let (mut e, t0, _) = online_with_lighting(&always_on);
        e.set_pattern([0, 0, 0, 2]);
        let a = e.tick(t0 + Duration::from_millis(1));
        assert!(sends(&a).iter().all(|f| f[..4] != [0x01, 0x0B, 0x88, 0x04]));
        assert!(a
            .iter()
            .any(|x| matches!(x, Action::Log(l) if l.contains("not Active"))));
    }

    #[test]
    fn saved_original_from_a_crash_wins_over_device_state() {
        let t0 = Instant::now();
        let mut e = Engine::new(
            Config::default(),
            t0,
            Some(Original {
                kinds: [2, 2, 2, 1],
                work_times: Some([10; 4]),
            }),
        );
        e.on_connect(t0);
        e.on_frame(&ONLINE_ON, t0);
        e.on_frame(&FW_TESTED, t0);
        let mut left_by_crash = LIGHTING;
        left_by_crash[8] = 0; // key 1 off, as a crashed run left it
        let a = e.on_frame(&left_by_crash, t0);
        assert!(!a.iter().any(|x| matches!(x, Action::SaveOriginal(_))));
        let restore = sends(&e.on_shutdown());
        assert!(restore
            .iter()
            .any(|f| f[..6] == [0x01, 0x0B, 0x88, 0x04, 0x04, 0] && f[8] == 2));
    }

    #[test]
    fn wake_press_release_is_not_a_fallback() {
        let (mut e, t0) = engine(Some(300));
        e.on_connect(t0);
        e.tick(t0 + Duration::from_secs(300));
        assert_eq!(e.mode(), Some(Mode::Native));
        e.on_native_reports(&[], t0 + Duration::from_secs(400));
        // The wake press's release arrives right after resuming.
        assert!(e
            .on_native_reports(&[], t0 + Duration::from_millis(400_300))
            .is_empty());
    }

    fn key_reply(i: u8, entries: &[u8]) -> Vec<u8> {
        let mut f = vec![0x81, 0x06, 0x50, 0x11, i, 0x01, (entries.len() / 2) as u8];
        f.extend_from_slice(entries);
        f
    }

    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }

    /// Online, key table of our unit read, then handed back after 300 s.
    fn handed_back_with_table() -> (Engine, Instant) {
        let (mut e, t0) = engine(Some(300));
        e.on_connect(t0);
        let a = e.on_frame(&ONLINE_ON, t0);
        e.on_frame(&FW_TESTED, t0);
        let reads: Vec<Vec<u8>> = sends(&a)
            .into_iter()
            .filter(|f| f[..4] == [0x01, 0x06, 0x50, 0x01])
            .collect();
        assert_eq!(
            reads.len(),
            6,
            "all six slots requested when the unit comes online"
        );
        for (i, entries) in [
            &[0x03, 0x08, 0x02, 0x08][..],
            &[0x02, 0x01],
            &[0x02, 0x29],
            &[0x02, 0x01],
            &[0x02, 0x01],
            &[0x02, 0x01],
        ]
        .iter()
        .enumerate()
        {
            e.on_frame(&key_reply(i as u8, entries), t0);
        }
        assert!(e.key_table_read_at().is_some());
        assert!(sends(&e.tick(t0 + Duration::from_secs(1)))
            .iter()
            .all(|f| f[..3] != [0x01, 0x06, 0x50]));
        e.tick(t0 + Duration::from_secs(300));
        assert_eq!(e.mode(), Some(Mode::Native));
        (e, t0)
    }

    #[test]
    fn wake_press_counts_when_the_table_names_the_control() {
        let (mut e, t0) = handed_back_with_table();
        let t = t0 + Duration::from_secs(400);
        // Super+E split across two batches; held (push-to-talk).
        let a = e.on_native_reports(&[hex("03 08 00 00 00 00 00 00 00")], t);
        assert_eq!(e.mode(), Some(Mode::Vendor));
        assert!(emits(&a).iter().all(|x| !matches!(x, Event::Button { .. })));
        let a = e.on_native_reports(
            &[hex("03 08 00 08 00 00 00 00 00")],
            t + Duration::from_millis(20),
        );
        assert!(emits(&a).contains(&Event::Button {
            button: Button::Key1,
            pressed: true
        }));
        // The vendor channel repeating the press is swallowed; its release ends it.
        assert!(emits(&e.on_frame(
            &[0x8B, 0x10, 0x6F, 0x01, 0x00],
            t + Duration::from_millis(500)
        ))
        .is_empty());
        let a = e.on_frame(&[0x8B, 0x10, 0x6F, 0x00, 0x00], t + Duration::from_secs(3));
        assert_eq!(
            emits(&a),
            vec![Event::Button {
                button: Button::Key1,
                pressed: false
            }]
        );
        // A later native release does not release again.
        assert!(emits(&e.on_native_reports(
            &[hex("03 00 00 00 00 00 00 00 00")],
            t + Duration::from_secs(4)
        ))
        .is_empty());
    }

    #[test]
    fn wake_release_can_come_natively_or_time_out() {
        let (mut e, t0) = handed_back_with_table();
        let t = t0 + Duration::from_secs(400);
        e.on_native_reports(&[hex("03 00 00 29 00 00 00 00 00")], t);
        let a = e.on_native_reports(
            &[hex("03 00 00 00 00 00 00 00 00")],
            t + Duration::from_secs(2),
        );
        assert_eq!(
            emits(&a),
            vec![Event::Button {
                button: Button::Key3,
                pressed: false
            }]
        );
        assert!(
            sends(&a).is_empty(),
            "a wake release is not a firmware fallback"
        );

        let (mut e, t0) = handed_back_with_table();
        let t = t0 + Duration::from_secs(400);
        e.on_native_reports(&[hex("03 00 00 29 00 00 00 00 00")], t);
        assert!(emits(&e.tick(t + Duration::from_secs(59))).is_empty());
        let a = e.tick(t + Duration::from_secs(60));
        assert!(emits(&a).contains(&Event::Button {
            button: Button::Key3,
            pressed: false
        }));
    }

    #[test]
    fn ambiguous_or_unread_wake_press_only_wakes() {
        let (mut e, t0) = handed_back_with_table();
        let a = e.on_native_reports(
            &[hex("03 00 00 01 00 00 00 00 00")],
            t0 + Duration::from_secs(400),
        );
        assert_eq!(e.mode(), Some(Mode::Vendor));
        assert!(emits(&a).iter().all(|x| !matches!(x, Event::Button { .. })));
        // Without a table nothing can be named.
        let (mut e, t0) = engine(Some(300));
        e.on_connect(t0);
        e.tick(t0 + Duration::from_secs(300));
        let a = e.on_native_reports(
            &[hex("03 00 00 29 00 00 00 00 00")],
            t0 + Duration::from_secs(400),
        );
        assert!(emits(&a).iter().all(|x| !matches!(x, Event::Button { .. })));
    }

    /// A lighting reply with the given effects and work times.
    fn lighting_reply(kinds: [u8; 4], work: [u8; 4]) -> [u8; 28] {
        let mut r = LIGHTING;
        for i in 0..4 {
            r[8 + 5 * i] = kinds[i];
            r[9 + 5 * i] = work[i];
        }
        r
    }

    #[test]
    fn partial_change_elsewhere_adopts_only_that_led() {
        let (mut e, t0) = engine(None);
        e.on_connect(t0);
        e.on_frame(&ONLINE_ON, t0);
        e.on_frame(&FW_TESTED, t0);
        e.on_frame(&LIGHTING, t0); // user's own: [2, 2, 2, 1], work 10
        e.set_pattern([0, 2, 2, 2]);
        e.set_steady(true);
        let w = e.tick(t0 + Duration::from_millis(1)); // ours: [0, 2, 2, 2], lit LEDs at 255
        assert!(sends(&w).iter().any(|f| f[..4] == [0x01, 0x0B, 0x88, 0x04]));
        e.on_disconnect();
        // Studio elsewhere changed only key 1 to solid; the rest still show our pattern.
        e.on_connect(t0 + Duration::from_secs(10));
        e.on_frame(&ONLINE_ON, t0 + Duration::from_secs(10));
        e.on_frame(&FW_TESTED, t0 + Duration::from_secs(10));
        e.on_frame(
            &lighting_reply([1, 2, 2, 2], [10, 255, 255, 255]),
            t0 + Duration::from_secs(10),
        );
        let o = e.original.unwrap();
        assert_eq!(
            o.kinds,
            [1, 2, 2, 1],
            "only key 1 adopted; knob keeps the user's solid"
        );
        assert_eq!(
            o.work_times,
            Some([10; 4]),
            "our steady 255 never becomes the original"
        );
    }

    /// Effects and work times the key unit would hold after `e`'s writes.
    fn record(e: &Engine) -> ([u8; 4], [u8; 4]) {
        let l = &e.lighting.as_ref().unwrap().lights;
        (l.map(|x| x.kind), l.map(|x| x.work_time))
    }

    fn plug_in(e: &mut Engine, (kinds, work): ([u8; 4], [u8; 4]), now: Instant) -> Vec<Action> {
        e.on_connect(now);
        e.on_frame(&ONLINE_ON, now);
        e.on_frame(&FW_TESTED, now);
        e.on_frame(&lighting_reply(kinds, work), now)
    }

    #[test]
    fn switching_between_computers_keeps_the_users_light_settings() {
        let user = ([2, 1, 0, 1], [10; 4]);
        let original = Original {
            kinds: user.0,
            work_times: Some(user.1),
        };
        let (mut a, t0) = engine(None);
        let (mut b, _) = engine(None);
        let mut now = t0;
        let mut on_unit = user;
        for pattern in [[0, 0, 0, 2], [0, 1, 0, 1], [0, 2, 2, 2], [1, 1, 1, 1]] {
            for (e, steady) in [(&mut a, true), (&mut b, false)] {
                now += Duration::from_secs(10);
                plug_in(e, on_unit, now);
                assert_eq!(e.original, Some(original));
                e.set_pattern(pattern);
                e.set_steady(steady);
                e.tick(now + Duration::from_secs(1));
                on_unit = record(e);
                assert_eq!(on_unit.0, pattern);
                e.on_disconnect(); // switched away, nothing restored
            }
        }
        // Whichever computer stops its daemon restores the user's settings.
        now += Duration::from_secs(10);
        plug_in(&mut a, on_unit, now);
        let a = a.on_shutdown();
        let last = sends(&a)
            .into_iter()
            .rfind(|f| f[..4] == [0x01, 0x0B, 0x88, 0x04])
            .unwrap();
        assert_eq!([last[8], last[13], last[18], last[23]], user.0);
        assert_eq!([last[9], last[14], last[19], last[24]], user.1);
    }

    #[test]
    fn polls_quickly_until_a_freshly_powered_receiver_answers() {
        let (mut e, t0) = engine(None);
        let polls = |e: &mut Engine, from: u64, to: u64| -> usize {
            (from..to)
                .step_by(50)
                .flat_map(|ms| sends(&e.tick(t0 + Duration::from_millis(ms))))
                .filter(|f| f[..] == status::ONLINE_REQUEST[..])
                .count()
        };
        e.on_connect(t0);
        assert_eq!(
            polls(&mut e, 0, 2000),
            4,
            "every 0.5 s while nothing answers"
        );
        let t = t0 + Duration::from_millis(2000);
        e.on_frame(&ONLINE_ON, t);
        e.on_frame(&FW_TESTED, t);
        e.on_frame(&LIGHTING, t);
        e.receiver_firmware = Some("4.6.3".into());
        assert_eq!(polls(&mut e, 2000, 12_500), 3, "then every 5 s");
        // A key unit that stays off is not polled quickly forever.
        let (mut e, _) = engine(None);
        e.on_connect(t0);
        polls(&mut e, 0, 10_000);
        assert!(polls(&mut e, 10_000, 30_000) <= 5);
    }

    #[test]
    fn pattern_left_by_a_version_without_markers_is_not_the_original() {
        let (mut e, t0) = engine(None);
        plug_in(&mut e, ([0, 0, 0, 2], [10, 10, 10, 255]), t0);
        assert_eq!(e.original, Some(Original::FACTORY));
    }

    #[test]
    fn a_write_that_landed_unseen_is_not_taken_for_a_change() {
        let (mut e, t0) = engine(None);
        e.on_connect(t0);
        e.on_frame(&ONLINE_ON, t0);
        e.on_frame(&FW_TESTED, t0);
        e.on_frame(&LIGHTING, t0);
        e.set_pattern([0, 1, 0, 1]); // done-like, not steady
        e.tick(t0 + Duration::from_millis(1));
        e.set_pattern([0, 0, 0, 2]);
        let w = e.tick(t0 + Duration::from_secs(1)); // we think this is on the LEDs
        assert!(sends(&w).iter().any(|f| f[..4] == [0x01, 0x0B, 0x88, 0x04]));
        assert_eq!(
            e.lighting.as_ref().unwrap().lights.map(|l| l.kind),
            [0, 0, 0, 2]
        );
        e.on_disconnect();
        // ...but only the first pattern landed.
        e.on_connect(t0 + Duration::from_secs(10));
        e.on_frame(&ONLINE_ON, t0 + Duration::from_secs(10));
        e.on_frame(&FW_TESTED, t0 + Duration::from_secs(10));
        let a = e.on_frame(
            &lighting_reply([0, 1, 0, 1], [10; 4]),
            t0 + Duration::from_secs(10),
        );
        assert!(!a.iter().any(|x| matches!(x, Action::SaveOriginal(_))));
        assert_eq!(e.original.unwrap().kinds, [2, 2, 2, 1]);
    }

    #[test]
    fn untested_firmware_leaves_the_leds_alone_unless_allowed() {
        let led = |a: &[Action]| {
            sends(a)
                .into_iter()
                .filter(|f| f[..4] == [0x01, 0x0B, 0x88, 0x04])
                .count()
        };
        let (mut e, t0) = engine(None);
        e.on_connect(t0);
        e.on_frame(&ONLINE_ON, t0);
        e.on_frame(&LIGHTING, t0);
        e.set_pattern([0, 2, 2, 2]);
        // Version not read yet: wait.
        assert_eq!(led(&e.tick(t0 + Duration::from_millis(1))), 0);
        let mut fw = FW_TESTED;
        fw[12] = 9; // 4.6.9
        e.on_frame(&fw, t0);
        assert_eq!(e.firmware_tested(), Some(false));
        let a = e.tick(t0 + Duration::from_millis(2));
        assert_eq!(led(&a), 0);
        assert!(a
            .iter()
            .any(|x| matches!(x, Action::Log(m) if m.contains("4.6.9 is untested"))));
        // Warned once.
        assert!(!e
            .tick(t0 + Duration::from_millis(3))
            .iter()
            .any(|x| matches!(x, Action::Log(_))));
        e.set_untested_firmware(true);
        assert!(led(&e.tick(t0 + Duration::from_millis(4))) > 0);
    }

    #[test]
    fn led_settings_changed_elsewhere_become_the_ones_restored() {
        let (mut e, t0) = engine(None);
        e.on_connect(t0);
        e.on_frame(&ONLINE_ON, t0);
        e.on_frame(&FW_TESTED, t0);
        e.on_frame(&LIGHTING, t0); // user's own: breathing, breathing, breathing, solid
        e.set_pattern([0, 2, 2, 2]);
        e.tick(t0 + Duration::from_millis(1)); // our pattern written
        let ours = e.lighting.clone().unwrap();

        // Unplugged and back with our pattern still on the LEDs: keep the original.
        e.on_disconnect();
        e.on_connect(t0 + Duration::from_secs(10));
        e.on_frame(&ONLINE_ON, t0 + Duration::from_secs(10));
        e.on_frame(&FW_TESTED, t0 + Duration::from_secs(10));
        let mut reply = LIGHTING;
        for (i, l) in ours.lights.iter().enumerate() {
            reply[8 + 5 * i] = l.kind;
            reply[9 + 5 * i] = l.work_time;
        }
        let a = e.on_frame(&reply, t0 + Duration::from_secs(10));
        assert!(!a.iter().any(|x| matches!(x, Action::SaveOriginal(_))));
        assert_eq!(e.original.unwrap().kinds, [2, 2, 2, 1]);

        // Unplugged, Studio sets every LED solid, back again: adopt that.
        e.on_disconnect();
        e.on_connect(t0 + Duration::from_secs(20));
        e.on_frame(&ONLINE_ON, t0 + Duration::from_secs(20));
        e.on_frame(&FW_TESTED, t0 + Duration::from_secs(20));
        let mut studio = LIGHTING;
        for i in 0..4 {
            studio[8 + 5 * i] = 1;
        }
        let a = e.on_frame(&studio, t0 + Duration::from_secs(20));
        assert!(a.contains(&Action::SaveOriginal(Some(Original {
            kinds: [1, 1, 1, 1],
            work_times: Some([10; 4])
        }))));
        // Later reads (our own writes) do not replace it again.
        e.set_pattern([0, 2, 2, 2]);
        e.tick(t0 + Duration::from_secs(21));
        e.on_frame(&reply, t0 + Duration::from_secs(25));
        assert_eq!(e.original.unwrap().kinds, [1, 1, 1, 1]);
    }

    #[test]
    fn shutdown_hands_back_once() {
        let (mut e, t0) = engine(None);
        e.on_connect(t0);
        assert_eq!(
            sends(&e.on_shutdown()),
            vec![status::software_online(false).to_vec()]
        );
        assert!(e.on_shutdown().is_empty());
    }
}
