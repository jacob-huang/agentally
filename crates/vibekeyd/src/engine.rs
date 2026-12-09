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
//!   touched the unit: resume vendor mode.

use std::time::{Duration, Instant};

use vibekey_api::{Battery, Button, Event, Mode};
use vibekey_proto::{settings, status, Control, VendorKeyEvent};

#[derive(Debug, Clone)]
pub struct Config {
    pub heartbeat_interval: Duration,
    /// `None` keeps vendor mode forever (drains the key unit's battery).
    pub idle_handoff: Option<Duration>,
    /// How often to ask the receiver whether the key unit is reachable.
    pub online_poll: Duration,
    /// How often to refresh battery and charging state.
    pub battery_poll: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            heartbeat_interval: Duration::from_millis(800),
            idle_handoff: Some(Duration::from_secs(300)),
            online_poll: Duration::from_secs(5),
            battery_poll: Duration::from_secs(60),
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
    next_battery_poll: Instant,
    last_input: Option<Instant>,
    /// Start of the idle window (last input, connect, or resume).
    idle_since: Instant,
    last_echo: Option<Instant>,
    heartbeats_sent: u64,
}

impl Engine {
    pub fn new(cfg: Config, now: Instant) -> Engine {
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
            next_battery_poll: now,
            last_input: None,
            idle_since: now,
            last_echo: None,
            heartbeats_sent: 0,
        }
    }

    /// Receiver opened: take control and ask for versions and presence.
    pub fn on_connect(&mut self, now: Instant) -> Vec<Action> {
        self.connected = true;
        self.key_unit_online = None;
        self.receiver_firmware = None;
        self.key_unit_firmware = None;
        self.last_echo = None;
        let mut out = vec![Action::Send(settings::DONGLE_VERSION_REQUEST.to_vec())];
        out.extend(self.enter_vendor(now));
        self.next_online_poll = now; // poll on the first tick
        out
    }

    /// Receiver vanished or an I/O error closed it.
    pub fn on_disconnect(&mut self) -> Vec<Action> {
        if !self.connected {
            return vec![];
        }
        self.connected = false;
        self.key_unit_online = None;
        vec![self.device_event_inner(None)]
    }

    /// Daemon stopping: hand control back so the keys keep working natively.
    pub fn on_shutdown(&mut self) -> Vec<Action> {
        if !self.connected || self.mode == Mode::Native {
            return vec![];
        }
        self.mode = Mode::Native;
        vec![
            Action::Send(status::software_online(false).to_vec()),
            Action::Log("handing control back to firmware".into()),
        ]
    }

    /// Any report on the standard HID interface.
    pub fn on_native_report(&mut self, now: Instant) -> Vec<Action> {
        match self.mode {
            Mode::Native => {
                let mut out = vec![Action::Log("input while handed back: resuming vendor mode".into())];
                out.extend(self.enter_vendor(now));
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

    pub fn tick(&mut self, now: Instant) -> Vec<Action> {
        let mut out = vec![];
        if !self.connected {
            return out;
        }
        if self.mode == Mode::Vendor {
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
            self.next_online_poll = now + self.cfg.online_poll;
        }
        if self.key_unit_online == Some(true) && now >= self.next_battery_poll {
            out.push(Action::Send(status::BATTERY_REQUEST.to_vec()));
            self.next_battery_poll = now + self.cfg.battery_poll;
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
            out.push(Action::Emit(match ev.control {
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
            }));
        } else if status::is_online_reply(f) {
            if let Ok(online) = status::parse_online(f) {
                if self.key_unit_online != Some(online) {
                    self.key_unit_online = Some(online);
                    out.push(self.device_event());
                    if online {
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
        } else if settings::is_dongle_version_reply(f) {
            if let Ok(v) = settings::parse_version(f) {
                self.receiver_firmware = Some(format!("{}.{}.{}", v.0, v.1, v.2));
                out.push(Action::Log(format!("receiver firmware {}.{}.{}", v.0, v.1, v.2)));
            }
        } else if settings::is_firmware_version_reply(f) {
            if let Ok(v) = settings::parse_version(f) {
                self.key_unit_firmware = Some(format!("{}.{}.{}", v.0, v.1, v.2));
                out.push(Action::Log(format!("key unit firmware {}.{}.{}", v.0, v.1, v.2)));
            }
        } else if let Some((kind, value)) = settings::parse_state_notice(f) {
            out.push(Action::Log(format!("state notice 0x{kind:02x} = {value}")));
            // Standby or link change: re-check presence now instead of in 5 s.
            self.next_online_poll = now;
        }
        out
    }

    fn enter_vendor(&mut self, now: Instant) -> Vec<Action> {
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
        (Engine::new(cfg, t0), t0)
    }

    const ONLINE_ON: [u8; 5] = [0x06, 0x03, 0x0A, 0x11, 0x01];
    const ONLINE_OFF: [u8; 5] = [0x06, 0x03, 0x0A, 0x11, 0x00];

    #[test]
    fn connect_takes_control_and_heartbeats_on_schedule() {
        let (mut e, t0) = engine(None);
        let a = e.on_connect(t0);
        let s = sends(&a);
        assert!(s.contains(&status::software_online(true).to_vec()));
        assert!(s.contains(&status::HEARTBEAT.to_vec()));
        assert_eq!(e.mode(), Some(Mode::Vendor));
        // First tick polls presence but does not heartbeat again yet.
        let s = sends(&e.tick(t0 + Duration::from_millis(10)));
        assert_eq!(s, vec![status::ONLINE_REQUEST.to_vec()]);
        let s = sends(&e.tick(t0 + Duration::from_millis(810)));
        assert_eq!(s, vec![status::HEARTBEAT.to_vec()]);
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
            Event::Button { button: Button::Key1, pressed: true }
        );
        assert_eq!(
            emits(&e.on_frame(&[0x8B, 0x10, 0x73, 0x01, 0x05], t0)),
            vec![Event::Knob { delta: -1 }]
        );
        assert_eq!(
            emits(&e.on_frame(&[0x8B, 0x10, 0x6E, 0x00, 0x03], t0)),
            vec![Event::Button { button: Button::Knob, pressed: false }]
        );
    }

    #[test]
    fn idle_handoff_then_resume_on_native_input() {
        let (mut e, t0) = engine(Some(300));
        e.on_connect(t0);
        e.on_frame(&[0x8B, 0x10, 0x6F, 0x01, 0x00], t0 + Duration::from_secs(10));
        // 299 s after the last input: still vendor.
        e.tick(t0 + Duration::from_secs(309));
        assert_eq!(e.mode(), Some(Mode::Vendor));
        let a = e.tick(t0 + Duration::from_secs(310));
        assert_eq!(sends(&a), vec![status::software_online(false).to_vec()]);
        assert_eq!(e.mode(), Some(Mode::Native));
        // No heartbeats while handed back.
        let s = sends(&e.tick(t0 + Duration::from_secs(400)));
        assert!(!s.contains(&status::HEARTBEAT.to_vec()));
        let a = e.on_native_report(t0 + Duration::from_secs(401));
        assert!(sends(&a).contains(&status::HEARTBEAT.to_vec()));
        assert_eq!(e.mode(), Some(Mode::Vendor));
    }

    #[test]
    fn presence_changes_are_reported_once() {
        let (mut e, t0) = engine(None);
        e.on_connect(t0);
        let a = e.on_frame(&ONLINE_ON, t0);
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
        let reply = [0x81, 0x01, 0x02, 0x11, 0x09, 0x10, 0x64, 0x00, 0xDE, 0x01, 0x01];
        let ev = emits(&e.on_frame(&reply, t0));
        assert_eq!(
            ev,
            vec![Event::Battery {
                battery: Battery { millivolts: 4105, percent: Some(100), charging: Some(true) }
            }]
        );
        // Notice with a new voltage but the same level: silent, charging kept.
        let notice = [0x0B, 0x7B, 0x0F, 0x10, 0x18, 0x64, 0xCB, 0x01];
        assert!(emits(&e.on_frame(&notice, t0)).is_empty());
        assert_eq!(e.battery().unwrap().millivolts, 4111);
        assert_eq!(e.battery().unwrap().charging, Some(true));
    }

    #[test]
    fn shutdown_hands_back_once() {
        let (mut e, t0) = engine(None);
        e.on_connect(t0);
        assert_eq!(sends(&e.on_shutdown()), vec![status::software_online(false).to_vec()]);
        assert!(e.on_shutdown().is_empty());
    }
}
