//! vibekey configuration: built-in defaults (`default.toml`) overlaid with
//! the user's `config.toml`, validated into [`Config`].

pub mod keys;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use toml::{Table, Value};
use vibekey_api::{AgentState, Button, Gesture};

pub use keys::Combo;

/// The built-in defaults, with comments: also the template for `config init`.
pub const DEFAULT_TOML: &str = include_str!("../default.toml");

/// `$XDG_CONFIG_HOME/vibekey/config.toml` (default `~/.config`).
pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("vibekey").join("config.toml"))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    None,
    Ack,
    /// One or more shortcuts pressed in sequence.
    Keys(Vec<Combo>),
    Text(String),
    Command(String),
    /// Mouse wheel steps; positive scrolls up.
    Scroll(i32),
    /// Keep a shortcut pressed until the control is released (hold only).
    Hold { combo: Combo, listening: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookOutcome {
    State(AgentState),
    End,
    Ignore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateLights {
    /// Effect per LED `[key1, key2, key3, knob]`: 0 off, 1 solid, 2 breathe.
    pub pattern: [u8; 4],
    pub steady: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Gestures {
    pub hold: Duration,
    pub double_tap: Duration,
    pub debounce: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sessions {
    pub done_decay: Duration,
    pub working_stale: Duration,
    pub forget: Duration,
    pub ack_on_any_key: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub idle_handoff: Option<Duration>,
    pub drive_lights: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub gestures: Gestures,
    bindings: HashMap<(Button, Gesture), Action>,
    lights: HashMap<AgentState, StateLights>,
    pub sessions: Sessions,
    pub device: Device,
    hooks: HashMap<String, HashMap<String, HookOutcome>>,
}

impl Config {
    /// Built-in defaults only.
    pub fn builtin() -> Config {
        Config::parse(None).expect("built-in default config is valid")
    }

    /// Defaults overlaid with `user` (TOML text).
    pub fn parse(user: Option<&str>) -> Result<Config, String> {
        let mut base: Table = DEFAULT_TOML.parse().map_err(|e| format!("built-in defaults: {e}"))?;
        if let Some(text) = user {
            let over: Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
            merge(&mut base, over, &mut Vec::new());
        }
        validate(base)
    }

    /// Load from `path`; a missing file means built-in defaults.
    pub fn load(path: &Path) -> Result<Config, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Config::parse(Some(&text)).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::builtin()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Merged TOML (defaults plus user file) for display.
    pub fn effective_toml(user: Option<&str>) -> Result<String, String> {
        let mut base: Table = DEFAULT_TOML.parse().map_err(|e| format!("built-in defaults: {e}"))?;
        if let Some(text) = user {
            let over: Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
            merge(&mut base, over, &mut Vec::new());
        }
        toml::to_string(&base).map_err(|e| e.to_string())
    }

    pub fn action(&self, control: Button, gesture: Gesture) -> &Action {
        self.bindings.get(&(control, gesture)).unwrap_or(&Action::None)
    }

    /// Whether a gesture has a binding (a bound `double` delays `tap`, a
    /// bound `hold` ends a press as a hold rather than a tap).
    pub fn is_bound(&self, control: Button, gesture: Gesture) -> bool {
        !matches!(self.action(control, gesture), Action::None)
    }

    pub fn lights(&self, state: AgentState) -> StateLights {
        self.lights[&state]
    }

    /// Map an agent hook event. `detail` (e.g. a notification type) is tried
    /// as `"Event:detail"` first. Unknown agents and events are ignored.
    pub fn hook(&self, agent: &str, event: &str, detail: Option<&str>) -> HookOutcome {
        let Some(table) = self.hooks.get(agent) else {
            return HookOutcome::Ignore;
        };
        detail
            .and_then(|d| table.get(&format!("{event}:{d}")))
            .or_else(|| table.get(event))
            .copied()
            .unwrap_or(HookOutcome::Ignore)
    }

    pub fn hook_agents(&self) -> impl Iterator<Item = &str> {
        self.hooks.keys().map(String::as_str)
    }
}

/// Recursive table merge. Binding values (`bindings.<control>.<gesture>`)
/// are replaced whole, so `{ command = … }` never mixes with a default
/// `{ hold = … }`.
fn merge(base: &mut Table, over: Table, path: &mut Vec<String>) {
    for (k, v) in over {
        let leaf = path.len() == 2 && path[0] == "bindings";
        match (base.get_mut(&k), v) {
            (Some(Value::Table(b)), Value::Table(o)) if !leaf => {
                path.push(k);
                merge(b, o, path);
                path.pop();
            }
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    gestures: RawGestures,
    bindings: BTreeMap<String, BTreeMap<String, Value>>,
    lights: BTreeMap<String, RawLights>,
    sessions: RawSessions,
    device: RawDevice,
    hooks: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGestures {
    hold_ms: u64,
    double_tap_ms: u64,
    debounce_ms: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLights {
    // Optional so an unknown state name is reported as such, not as a
    // missing field.
    key1: Option<String>,
    key2: Option<String>,
    key3: Option<String>,
    knob: Option<String>,
    #[serde(default = "yes")]
    steady: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSessions {
    done_decay_s: u64,
    working_stale_s: u64,
    forget_s: u64,
    ack_on_any_key: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDevice {
    idle_handoff_s: u64,
    drive_lights: bool,
}

fn validate(t: Table) -> Result<Config, String> {
    let raw: Raw = Value::Table(t).try_into().map_err(|e: toml::de::Error| e.to_string())?;

    let g = &raw.gestures;
    if !(100..=5000).contains(&g.hold_ms) {
        return Err(format!("gestures.hold_ms = {} (allowed 100-5000)", g.hold_ms));
    }
    if !(50..=2000).contains(&g.double_tap_ms) {
        return Err(format!("gestures.double_tap_ms = {} (allowed 50-2000)", g.double_tap_ms));
    }
    if g.debounce_ms > 200 {
        return Err(format!("gestures.debounce_ms = {} (allowed 0-200)", g.debounce_ms));
    }

    let mut bindings = HashMap::new();
    for (control, gestures) in &raw.bindings {
        let button = Button::parse(control)
            .ok_or_else(|| format!("bindings.{control}: unknown control (key1, key2, key3, knob)"))?;
        for (gname, value) in gestures {
            let at = format!("bindings.{control}.{gname}");
            let gesture = Gesture::parse(gname)
                .filter(|g| *g != Gesture::Release)
                .ok_or_else(|| format!("{at}: unknown gesture (tap, double, hold, left, right, press_left, press_right)"))?;
            if gesture.is_rotation() && button != Button::Knob {
                return Err(format!("{at}: only the knob turns"));
            }
            let action = parse_action(value).map_err(|e| format!("{at}: {e}"))?;
            if matches!(action, Action::Hold { .. }) && gesture != Gesture::Hold {
                return Err(format!("{at}: {{ hold = … }} only works on the hold gesture"));
            }
            bindings.insert((button, gesture), action);
        }
    }

    let mut lights = HashMap::new();
    for (name, l) in &raw.lights {
        let state = AgentState::parse(name).ok_or_else(|| {
            format!("lights.{name}: unknown state (waiting, error, listening, working, done, idle)")
        })?;
        let effect = |led: &str, v: &Option<String>| match v.as_deref() {
            Some("off") => Ok(0),
            Some("solid") => Ok(1),
            Some("breathe") => Ok(2),
            Some(v) => Err(format!("lights.{name}.{led} = {v:?} (off, solid, breathe)")),
            None => Err(format!("lights.{name}.{led} missing")),
        };
        lights.insert(
            state,
            StateLights {
                pattern: [
                    effect("key1", &l.key1)?,
                    effect("key2", &l.key2)?,
                    effect("key3", &l.key3)?,
                    effect("knob", &l.knob)?,
                ],
                steady: l.steady,
            },
        );
    }
    for s in AgentState::ALL {
        if !lights.contains_key(&s) {
            return Err(format!("lights.{} missing", s.name()));
        }
    }

    let mut hooks = HashMap::new();
    for (agent, table) in &raw.hooks {
        let mut m = HashMap::new();
        for (event, v) in table {
            let outcome = match v.as_str() {
                "end" => HookOutcome::End,
                "ignore" => HookOutcome::Ignore,
                s => HookOutcome::State(AgentState::parse(s).ok_or_else(|| {
                    format!("hooks.{agent}.{event} = {s:?} (a state, \"end\" or \"ignore\")")
                })?),
            };
            m.insert(event.clone(), outcome);
        }
        hooks.insert(agent.clone(), m);
    }

    let s = &raw.sessions;
    let secs = Duration::from_secs;
    Ok(Config {
        gestures: Gestures {
            hold: Duration::from_millis(g.hold_ms),
            double_tap: Duration::from_millis(g.double_tap_ms),
            debounce: Duration::from_millis(g.debounce_ms),
        },
        bindings,
        lights,
        sessions: Sessions {
            done_decay: secs(s.done_decay_s.max(1)),
            working_stale: secs(s.working_stale_s.max(1)),
            forget: secs(s.forget_s.max(60)),
            ack_on_any_key: s.ack_on_any_key,
        },
        device: Device {
            idle_handoff: (raw.device.idle_handoff_s > 0).then(|| secs(raw.device.idle_handoff_s)),
            drive_lights: raw.device.drive_lights,
        },
        hooks,
    })
}

fn parse_action(v: &Value) -> Result<Action, String> {
    match v {
        Value::String(s) if s == "none" => Ok(Action::None),
        Value::String(s) if s == "ack" => Ok(Action::Ack),
        Value::String(s) => Ok(Action::Keys(vec![keys::parse_combo(s)?])),
        Value::Table(t) => {
            let only = |name: &str, allowed: &[&str]| -> Result<(), String> {
                match t.keys().find(|k| !allowed.contains(&k.as_str())) {
                    Some(k) => Err(format!("unexpected {k:?} next to {name:?}")),
                    None => Ok(()),
                }
            };
            if let Some(k) = t.get("keys") {
                only("keys", &["keys"])?;
                let list = match k {
                    Value::String(s) => vec![keys::parse_combo(s)?],
                    Value::Array(a) => a
                        .iter()
                        .map(|x| x.as_str().ok_or("keys must be strings".to_string()).and_then(keys::parse_combo))
                        .collect::<Result<_, _>>()?,
                    _ => return Err("keys must be a string or a list of strings".into()),
                };
                if list.is_empty() {
                    return Err("keys is empty".into());
                }
                Ok(Action::Keys(list))
            } else if let Some(x) = t.get("text") {
                only("text", &["text"])?;
                let s = x.as_str().ok_or("text must be a string")?;
                if let Some(c) = s.chars().find(|c| keys::char_key(*c).is_none()) {
                    return Err(format!("text contains {c:?}, which cannot be typed (US layout, ASCII only)"));
                }
                Ok(Action::Text(s.to_owned()))
            } else if let Some(x) = t.get("command") {
                only("command", &["command"])?;
                Ok(Action::Command(x.as_str().ok_or("command must be a string")?.to_owned()))
            } else if let Some(x) = t.get("scroll") {
                only("scroll", &["scroll"])?;
                let n = x.as_integer().ok_or("scroll must be an integer")?;
                if n == 0 || n.abs() > 20 {
                    return Err("scroll must be between -20 and 20, not 0".into());
                }
                Ok(Action::Scroll(n as i32))
            } else if let Some(x) = t.get("hold") {
                only("hold", &["hold", "listening"])?;
                let combo = keys::parse_combo(x.as_str().ok_or("hold must be a string")?)?;
                let listening = match t.get("listening") {
                    None => false,
                    Some(Value::Boolean(b)) => *b,
                    Some(_) => return Err("listening must be true or false".into()),
                };
                Ok(Action::Hold { combo, listening })
            } else {
                Err("expected one of keys, text, command, scroll, hold".into())
            }
        }
        _ => Err("expected a string (\"none\", \"ack\", a shortcut) or a table".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_defaults_are_valid_and_match_docs() {
        let c = Config::builtin();
        assert_eq!(c.action(Button::Key2, Gesture::Tap), &Action::Keys(vec![keys::parse_combo("Return").unwrap()]));
        assert_eq!(c.action(Button::Key3, Gesture::Tap), &Action::Keys(vec![keys::parse_combo("Escape").unwrap()]));
        assert_eq!(c.action(Button::Knob, Gesture::Right), &Action::Keys(vec![keys::parse_combo("Down").unwrap()]));
        assert!(!c.is_bound(Button::Key1, Gesture::Tap));
        assert_eq!(c.lights(AgentState::Waiting), StateLights { pattern: [0, 2, 2, 2], steady: true });
        assert_eq!(c.lights(AgentState::Idle), StateLights { pattern: [0, 0, 0, 1], steady: false });
        assert_eq!(c.hook("claude", "Stop", None), HookOutcome::State(AgentState::Done));
        assert_eq!(c.hook("claude", "Notification", Some("auth_success")), HookOutcome::Ignore);
        assert_eq!(c.hook("claude", "Notification", Some("idle_prompt")), HookOutcome::State(AgentState::Waiting));
        assert_eq!(c.hook("claude", "SessionEnd", None), HookOutcome::End);
        assert_eq!(c.hook("claude", "SubagentStop", None), HookOutcome::Ignore);
        assert_eq!(c.hook("codex", "Stop", None), HookOutcome::Ignore);
        assert_eq!(c.device.idle_handoff, Some(Duration::from_secs(300)));
    }

    #[test]
    fn user_file_overrides_only_what_it_names() {
        let c = Config::parse(Some(
            r#"
            [bindings.key1]
            hold = { hold = "F13", listening = true }
            [bindings.key2]
            tap = { keys = ["ctrl+a", "Return"] }
            [lights.done]
            knob = "off"
            [hooks.codex]
            stop = "done"
            [device]
            idle_handoff_s = 0
            "#,
        ))
        .unwrap();
        assert_eq!(
            c.action(Button::Key1, Gesture::Hold),
            &Action::Hold { combo: keys::parse_combo("F13").unwrap(), listening: true }
        );
        assert!(matches!(c.action(Button::Key2, Gesture::Tap), Action::Keys(k) if k.len() == 2));
        // Untouched defaults survive.
        assert!(c.is_bound(Button::Key3, Gesture::Tap));
        assert_eq!(c.lights(AgentState::Done).pattern, [0, 1, 0, 0]);
        assert_eq!(c.hook("codex", "stop", None), HookOutcome::State(AgentState::Done));
        assert_eq!(c.hook("claude", "Stop", None), HookOutcome::State(AgentState::Done));
        assert_eq!(c.device.idle_handoff, None);
    }

    #[test]
    fn binding_replaces_whole_action() {
        let c = Config::parse(Some("[bindings.key1]\nhold = { command = \"true\" }\n"));
        assert!(c.is_ok());
        let c = Config::parse(Some(
            "[bindings.key1]\nhold = { hold = \"F13\" }\n",
        ))
        .unwrap();
        let c2 = Config::effective_toml(Some("[bindings.key1]\nhold = { command = \"x\" }\n")).unwrap();
        assert!(!c2.contains("F13"));
        assert!(matches!(c.action(Button::Key1, Gesture::Hold), Action::Hold { .. }));
    }

    #[test]
    fn rejects_mistakes_with_a_location() {
        let err = |s: &str| Config::parse(Some(s)).unwrap_err();
        assert!(err("[bindings.key4]\ntap = \"a\"").contains("bindings.key4"));
        assert!(err("[bindings.key1]\nleft = \"a\"").contains("only the knob"));
        assert!(err("[bindings.key1]\ntap = { hold = \"a\" }").contains("hold gesture"));
        assert!(err("[bindings.key2]\ntap = \"ctlr+a\"").contains("unknown modifier"));
        assert!(err("[bindings.key2]\ntap = { text = \"héllo\" }").contains("cannot be typed"));
        assert!(err("[lights.done]\nknob = \"blink\"").contains("lights.done.knob"));
        assert!(err("[lights.busy]\nknob = \"solid\"").contains("unknown state"));
        assert!(err("[hooks.claude]\nStop = \"finished\"").contains("hooks.claude.Stop"));
        assert!(err("[gestures]\nhold_ms = 10").contains("hold_ms"));
        assert!(err("[sesions]\nforget_s = 1").contains("sesions"));
        assert!(err("not toml [").contains("expected") || !err("not toml [").is_empty());
    }
}
