//! Shared state between the device thread and socket clients: the latest
//! status snapshot and the list of event subscribers.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use agentally_api::{Event, Message, Problem, Status};

use agentally_config::{Config, DeliverMode};

use crate::sessions::Registry;

/// The loaded config and the one in effect for the focused application.
struct Configs {
    base: Arc<Config>,
    effective: Arc<Config>,
    /// Focused application as reported, and every name to match it by.
    app: Option<String>,
    names: Vec<String>,
    profile: Option<String>,
}

impl Configs {
    fn new(c: Config) -> Configs {
        let base = Arc::new(c);
        Configs {
            effective: base.clone(),
            base,
            app: None,
            names: Vec::new(),
            profile: None,
        }
    }

    fn set_base(&mut self, c: Config) -> bool {
        self.base = Arc::new(c);
        self.recompute()
    }

    fn set_focus(&mut self, app: Option<String>, names: Vec<String>) -> bool {
        self.app = app;
        self.names = names;
        self.recompute()
    }

    /// Re-derive the effective config; true if the profile changed.
    fn recompute(&mut self) -> bool {
        let names: Vec<&str> = self.names.iter().map(String::as_str).collect();
        let (effective, profile) = match self.base.profile_for(&names) {
            Some(p) => (Arc::new(self.base.with_profile(p)), Some(p.name.clone())),
            None => (self.base.clone(), None),
        };
        self.effective = effective;
        let changed = profile != self.profile;
        self.profile = profile;
        changed
    }
}

/// What a client asks the device thread for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceRequest {
    /// `device.use`: a device id or `auto`.
    Use(String),
    /// `device.setup`: a device id; it is set up on its first press.
    SetUp(String),
    /// `device.remove`: a set-up device id; unpaired and no longer set up.
    Remove(String),
}

/// Where the device thread answers a device request.
pub type UseReply = std::sync::mpsc::Sender<Result<(), String>>;

/// Lines buffered per subscriber before it is considered stuck and dropped.
const SUBSCRIBER_BACKLOG: usize = 256;

pub struct Hub {
    subscribers: Mutex<Vec<SyncSender<String>>>,
    status: Mutex<Status>,
    /// Agent sessions reported by hooks; read by the device thread.
    pub registry: Mutex<Registry>,
    /// Current config (base and, for the focused application, effective);
    /// replaced on reload by the device thread.
    config: Mutex<Configs>,
    /// Runtime delivery switch (CLI or `voice_deliver_toggle`); wins over
    /// `voice.deliver`, loses to a binding's own `deliver`.
    deliver_override: Mutex<Option<DeliverMode>>,
    /// `agentally keys --refresh`: re-read the key table on the next loop.
    pub keys_refresh: std::sync::atomic::AtomicBool,
    /// A newer release, if the last check found one.
    update: Mutex<Option<String>>,
    /// An `agentally fix-lights` step for the device thread, with where to
    /// send its frames.
    pub repair: Mutex<
        Option<(
            agentally_api::RepairStep,
            std::sync::mpsc::Sender<crate::repair::Reply>,
        )>,
    >,
    /// An `agentally device` request for the device thread, with where to send
    /// the settings.
    pub device_settings: Mutex<
        Option<(
            Option<agentally_api::DeviceChange>,
            std::sync::mpsc::Sender<crate::devsettings::Reply>,
        )>,
    >,
    /// A `device.use`, `device.setup` or `device.remove` request for the
    /// device thread, with where to send the outcome.
    pub device_request: Mutex<Option<(DeviceRequest, UseReply)>>,
}

impl Hub {
    pub fn new(config: Config) -> Hub {
        Hub {
            subscribers: Mutex::default(),
            status: Mutex::default(),
            registry: Mutex::default(),
            config: Mutex::new(Configs::new(config)),
            deliver_override: Mutex::new(None),
            keys_refresh: Default::default(),
            update: Mutex::default(),
            repair: Mutex::default(),
            device_settings: Mutex::default(),
            device_request: Mutex::default(),
        }
    }

    /// Delivery for voice bindings without their own `deliver`.
    pub fn deliver_mode(&self) -> DeliverMode {
        self.deliver_override
            .lock()
            .unwrap()
            .unwrap_or(self.config().voice.deliver_mode)
    }

    /// Set (or with `None` clear) the runtime switch. Refuses a mode the
    /// config cannot carry out ("command" without a command).
    pub fn set_deliver(&self, mode: Option<DeliverMode>) -> Result<DeliverMode, String> {
        if let Some(m) = mode {
            self.config().voice.delivering(m)?;
        }
        *self.deliver_override.lock().unwrap() = mode;
        let now = self.deliver_mode();
        log!(
            "voice: delivery {}{}",
            now.name(),
            if mode.is_some() {
                " (switched)"
            } else {
                " (from the config)"
            }
        );
        self.publish(Event::VoiceDeliver {
            mode: now.name().into(),
        });
        Ok(now)
    }

    /// The config in effect: the base config with the focused
    /// application's profile laid over it.
    pub fn config(&self) -> Arc<Config> {
        self.config.lock().unwrap().effective.clone()
    }

    pub fn set_config(&self, c: Config) {
        let changed = self.config.lock().unwrap().set_base(c);
        self.profile_changed(changed);
    }

    /// The focused application changed. `app` empty: no application.
    pub fn set_focus(&self, app: &str, names: &[String]) {
        let mut all: Vec<String> = names.to_vec();
        if !app.is_empty() {
            all.insert(0, app.to_owned());
        }
        let changed = self
            .config
            .lock()
            .unwrap()
            .set_focus((!app.is_empty()).then(|| app.to_owned()), all);
        self.profile_changed(changed);
    }

    fn profile_changed(&self, changed: bool) {
        if !changed {
            return;
        }
        let (name, app) = {
            let c = self.config.lock().unwrap();
            (c.profile.clone(), c.app.clone())
        };
        match &name {
            Some(n) => log!("profile {n} (focus: {})", app.as_deref().unwrap_or("?")),
            None => log!(
                "base bindings (focus: {})",
                app.as_deref().unwrap_or("none")
            ),
        }
        self.publish(Event::Profile { name, app });
    }

    pub fn publish(&self, event: Event) {
        let line = match serde_json::to_string(&Message::Event {
            t_ms: now_ms(),
            event,
        }) {
            Ok(l) => l,
            Err(_) => return,
        };
        let mut subs = self.subscribers.lock().unwrap();
        subs.retain(|tx| match tx.try_send(line.clone()) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                log!("dropping a subscriber that stopped reading");
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        });
    }

    pub fn subscribe(&self) -> Receiver<String> {
        let (tx, rx) = sync_channel(SUBSCRIBER_BACKLOG);
        self.subscribers.lock().unwrap().push(tx);
        rx
    }

    /// True if this is news.
    pub fn set_update(&self, version: Option<String>) -> bool {
        let mut u = self.update.lock().unwrap();
        let changed = *u != version;
        *u = version;
        changed
    }

    pub fn set_status(&self, status: Status) {
        *self.status.lock().unwrap() = status;
    }

    pub fn status(&self) -> Status {
        let mut s = self.status.lock().unwrap().clone();
        s.api = agentally_api::API_VERSION;
        s.subscribers = self.subscribers.lock().unwrap().len();
        // Sessions change between device-thread snapshots; read them live.
        let r = self.registry.lock().unwrap();
        s.agent_state = Some(r.aggregate());
        s.sessions = r.len();
        let silent = r.silent_hooks();
        drop(r);
        s.problems = problems(&s, &silent);
        s.voice_deliver = Some(self.deliver_mode().name().into());
        s.voice_deliver_switched = self.deliver_override.lock().unwrap().is_some();
        s.update = self.update.lock().unwrap().clone();
        {
            let c = self.config.lock().unwrap();
            s.focus_app = c.app.clone();
            s.profile = c.profile.clone();
        }
        s
    }
}

/// What is wrong, one line each, for the menus and `agentally fix`. The
/// details (and the hints) stay in the status fields and the log.
pub fn problems(s: &Status, silent: &[crate::sessions::SilentHooks]) -> Vec<Problem> {
    let mut v = Vec::new();
    let mut add = |kind: &str, text: String| {
        v.push(Problem {
            kind: kind.into(),
            text,
        })
    };
    if let Some(e) = &s.config_error {
        // agentallyd puts the file's path first.
        let e = s
            .config_path
            .as_deref()
            .and_then(|p| e.strip_prefix(p))
            .and_then(|r| r.strip_prefix(": "))
            .unwrap_or(e);
        add(
            "config",
            format!("Config not applied: {}", e.lines().next().unwrap_or("")),
        );
    }
    if s.injection_error.is_some() {
        add(
            "key_actions",
            "Key actions are off: agentally cannot press keys for you".into(),
        );
    }
    if s.input_grab_error.is_some() {
        add(
            "input_grab",
            "Input devices not held: a wake press can reach the desktop".into(),
        );
    }
    if let Some(e) = &s.device_error {
        // The driver's own sentence, which starts in lower case.
        let line = e.lines().next().unwrap_or("");
        let mut c = line.chars();
        let text = c
            .next()
            .map(|f| f.to_uppercase().chain(c).collect())
            .unwrap_or_default();
        add("device", text);
    }
    for h in silent {
        add(
            "hooks",
            format!(
                "{} hooks are not reporting (Orca saw it work in {})",
                agentally_api::agents::display_name(&h.agent),
                h.place
            ),
        );
    }
    v
}

/// Unix time in milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod focus_tests {
    use super::*;
    use agentally_api::Gesture;
    use agentally_config::Action;

    const PROFILES: &str = "[profiles.browser]\nmatch = [\"firefox\"]\n[profiles.browser.bindings.knob]\nright = \"Ctrl+Tab\"\n";

    fn right(h: &Hub) -> Action {
        h.config()
            .layout("au05")
            .action("knob", Gesture::Right)
            .clone()
    }

    #[test]
    fn focus_selects_the_profile_and_survives_reloads() {
        let h = Hub::new(Config::parse(Some(PROFILES)).unwrap());
        let base = right(&h);
        h.set_focus("org.gnome.Nautilus", &[]);
        assert_eq!(right(&h), base);
        assert_eq!(h.status().profile, None);
        h.set_focus("Firefox", &["org.mozilla.firefox".into()]);
        assert_ne!(right(&h), base);
        assert_eq!(h.status().profile.as_deref(), Some("browser"));
        assert_eq!(h.status().focus_app.as_deref(), Some("Firefox"));
        // A config reload keeps the focus and re-applies the profile.
        h.set_config(Config::parse(Some(PROFILES)).unwrap());
        assert_ne!(right(&h), base);
        // Profile removed from the config: back to the base bindings.
        h.set_config(Config::builtin());
        assert_eq!(right(&h), base);
        assert_eq!(h.status().profile, None);
        h.set_config(Config::parse(Some(PROFILES)).unwrap());
        h.set_focus("", &[]);
        assert_eq!(right(&h), base);
        assert_eq!(h.status().focus_app, None);
    }
}

#[cfg(test)]
mod problem_tests {
    use super::*;
    use crate::sessions::SilentHooks;

    #[test]
    fn problems_one_line_each() {
        let s = Status {
            config_path: Some("/h/.config/agentally/config.toml".into()),
            config_error: Some(
                "/h/.config/agentally/config.toml: unknown field `bogus`\nmore".into(),
            ),
            injection_error: Some("key actions disabled: …".into()),
            ..Status::default()
        };
        let p = problems(
            &s,
            &[SilentHooks {
                agent: "codex".into(),
                place: "web-shop".into(),
            }],
        );
        let kinds: Vec<&str> = p.iter().map(|p| p.kind.as_str()).collect();
        assert_eq!(kinds, ["config", "key_actions", "hooks"]);
        assert_eq!(p[0].text, "Config not applied: unknown field `bogus`");
        assert_eq!(
            p[2].text,
            "Codex hooks are not reporting (Orca saw it work in web-shop)"
        );
        assert!(problems(&Status::default(), &[]).is_empty());
    }

    #[test]
    fn a_device_error_is_a_problem() {
        let s = Status {
            device_error: Some(
                "cannot enable the Apple TV Siri Remote: no access to its hidraw node (…)\nmore"
                    .into(),
            ),
            ..Status::default()
        };
        let p = problems(&s, &[]);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].kind, "device");
        assert_eq!(
            p[0].text,
            "Cannot enable the Apple TV Siri Remote: no access to its hidraw node (…)"
        );
    }
}
