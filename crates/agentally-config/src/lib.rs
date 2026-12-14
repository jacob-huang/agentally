//! agentally configuration: built-in defaults (`default.toml`) overlaid with
//! the user's `config.toml`, validated into [`Config`].

pub mod keys;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use agentally_api::{AgentState, Button, Gesture, BRIGHTNESS_MAX, SPEED_MAX, SPEED_MIN};
use serde::Deserialize;
use toml::{Table, Value};

pub use keys::Combo;

/// The built-in defaults, with comments: also the template for `config init`.
pub const DEFAULT_TOML: &str = include_str!("../default.toml");

/// The one line a user gives their coding agent to get started (README,
/// `agentally setup`, the starter file).
pub const AGENT_PROMPT: &str =
    "Run `agentally config guide` and help me set up my Ulanzi AU05 keypad.";

/// A new config file with no settings: everything left out keeps the
/// built-in default. `agentally config edit` and the menus create it.
pub fn starter_toml() -> String {
    format!(
        "# agentally configuration. Put only the settings you change here;
# everything left out keeps the built-in default. agentallyd applies a change
# within a second of saving.
#
# Easiest: ask your coding agent, for example
#   {AGENT_PROMPT}
# and add what you want, such as \"Make the bottom key press Ctrl+C.\"
#
# Every setting, with comments: agentally config defaults
# Check this file:              agentally config check
"
    )
}

/// Create the config file with [`starter_toml`] if there is none. `true` if
/// it was created.
pub fn create_starter(path: &Path) -> std::io::Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // create_new: never overwrite a file that appeared meanwhile.
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut f) => {
            use std::io::Write;
            f.write_all(starter_toml().as_bytes())?;
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// `$XDG_CONFIG_HOME/agentally/config.toml` (default `~/.config`).
pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("agentally").join("config.toml"))
}

/// Before 0.3.0 the project was called vibekey. Moves its directories to the
/// new name once (config, state and data, and on macOS the logs and
/// Application Support), leaving a link at each old path for whatever still
/// points there. Returns what it did, for the log; errors leave things as
/// they were.
pub fn migrate_from_vibekey() -> Vec<String> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let base = |var: &str, default: &str| {
        std::env::var_os(var)
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(default))
    };
    let mut bases = vec![
        base("XDG_CONFIG_HOME", ".config"),
        base("XDG_STATE_HOME", ".local/state"),
        base("XDG_DATA_HOME", ".local/share"),
    ];
    if cfg!(target_os = "macos") {
        bases.push(home.join("Library/Logs"));
        bases.push(home.join("Library/Application Support"));
    }
    bases.iter().filter_map(|b| migrate_dir(b)).collect()
}

fn migrate_dir(base: &Path) -> Option<String> {
    let old = base.join("vibekey");
    let new = base.join("agentally");
    // Only a real directory, and only if nothing is at the new path yet.
    if !std::fs::symlink_metadata(&old).ok()?.is_dir() || std::fs::symlink_metadata(&new).is_ok() {
        return None;
    }
    if let Err(e) = std::fs::rename(&old, &new) {
        return Some(format!(
            "cannot move {} to {}: {e}",
            old.display(),
            new.display()
        ));
    }
    #[cfg(unix)]
    let _ = std::os::unix::fs::symlink("agentally", &old);
    Some(format!("moved {} to {}", old.display(), new.display()))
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
    Hold {
        combo: Combo,
        listening: bool,
    },
    /// Push-to-talk: record while held, transcribe on release (hold only).
    /// `deliver` overrides where the text goes for this gesture.
    Voice {
        deliver: Option<DeliverMode>,
    },
    /// Hands-free: start recording; the next press of the same control
    /// stops it and transcribes (tap or double).
    VoiceToggle {
        deliver: Option<DeliverMode>,
    },
    /// Switch the runtime delivery between typing and Orca.
    VoiceDeliverToggle,
    /// Show the next agent's Orca terminal, most urgent first; repeated
    /// presses cycle. Dictation then goes to that agent for a while.
    OrcaNext,
    /// Submit dictation: stop a running recording and press Return after its
    /// text, or press Return after the text still being transcribed, or
    /// just press Return.
    VoiceSubmit,
    /// Steps run in order: shortcuts, text, commands and waits.
    Macro(Vec<Step>),
}

/// One step of a macro.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Keys(Combo),
    Text(String),
    /// Started in the background; the macro does not wait for it.
    Command(String),
    Wait(Duration),
}

/// Most steps in one macro.
pub const MACRO_STEPS: usize = 64;
/// Longest total wait in one macro: actions run one at a time, so a macro
/// delays whatever is pressed after it.
pub const MACRO_WAIT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookOutcome {
    State(AgentState),
    End,
    Ignore,
    /// A working session becomes idle; any other state stays. For "the
    /// agent is at rest" signals that also follow a turn you interrupted,
    /// which sends no Stop.
    Settle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateLights {
    /// Effect per LED `[key1, key2, key3, knob]`: 0 off, 1 solid, 2 breathe.
    pub pattern: [u8; 4],
    pub steady: bool,
    /// LED brightness 0–20 in this state; `None`: the keypad's own (`agentally
    /// device set brightness`).
    pub brightness: Option<u8>,
    /// Breathing speed in this state; `None`: the keypad's own.
    pub speed: Option<u8>,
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
pub struct Orca {
    /// Poll `orca agent list` so agents without agentally hooks show too.
    pub poll: Option<Duration>,
    /// Orca CLI path; `None` falls back to voice.orca_cli, then the path
    /// hooks report, then `orca` on PATH.
    pub cli: Option<String>,
    /// How long an agent picked with `orca_next` stays the dictation target.
    pub select: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Updates {
    /// Look for a new release this often; `None` = never.
    pub check: Option<Duration>,
}

/// `[coding_agents]`: the model each coding agent runs with when agentally
/// opens it, by agent id; absent: the agent's own default.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CodingAgents {
    configure: HashMap<String, String>,
    fix: HashMap<String, String>,
}

impl CodingAgents {
    /// The model for `agent` (an id from `agentally_api::agents`): for
    /// fixing, its fix model if set, else its configure model.
    pub fn model(&self, agent: &str, fixing: bool) -> Option<&str> {
        let fix = fixing.then(|| self.fix.get(agent)).flatten();
        fix.or_else(|| self.configure.get(agent))
            .map(String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub idle_handoff: Option<Duration>,
    pub drive_lights: bool,
    /// Write the LEDs even on key-unit firmware not in TESTED_FIRMWARE.
    pub untested_firmware: bool,
}

/// A delivery choice by name, resolved against the `[voice]` settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliverMode {
    Type,
    Orca,
    Command,
}

impl DeliverMode {
    pub fn name(self) -> &'static str {
        match self {
            DeliverMode::Type => "type",
            DeliverMode::Orca => "orca",
            DeliverMode::Command => "command",
        }
    }

    pub fn parse(s: &str) -> Option<DeliverMode> {
        [DeliverMode::Type, DeliverMode::Orca, DeliverMode::Command]
            .into_iter()
            .find(|m| m.name() == s)
    }
}

/// Where the transcribed text goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Deliver {
    /// Typed on the virtual keyboard.
    Type,
    /// `sh -c` with the text on stdin and in `AGENTALLY_TEXT`.
    Command(String),
    /// `orca terminal send` to the Orca terminal of the agent that needs the
    /// user (or the most recent one); typed instead if none is known.
    /// `cli` overrides the path the hook reported.
    Orca { cli: Option<String> },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stt {
    /// OpenAI-compatible `POST …/audio/transcriptions` (multipart).
    Http {
        url: String,
        model: String,
        api_key_env: Option<String>,
    },
    /// `sh -c` with the WAV path in `AGENTALLY_WAV`; prints the text.
    Command(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Voice {
    /// PipeWire node to record from; `None` means find the AU05 microphone.
    pub source: Option<String>,
    /// Custom capture command (raw s16le mono 16 kHz on stdout).
    pub capture: Option<String>,
    /// Pressing this control while recording discards the recording.
    pub cancel: Option<Button>,
    pub max_duration: Duration,
    pub min_duration: Duration,
    /// Recordings quieter than this (RMS, dBFS) count as silence.
    pub silence_dbfs: f32,
    /// Bring the peak up towards -1 dBFS (by at most 30 dB) before sending.
    pub normalize: bool,
    pub stt: Stt,
    pub language: Option<String>,
    pub prompt: Option<String>,
    pub timeout: Duration,
    pub deliver: Deliver,
    /// The configured `voice.deliver` by name.
    pub deliver_mode: DeliverMode,
    deliver_command: Option<String>,
    orca_cli: Option<String>,
    pub trailing_space: bool,
    /// Press Return after the text.
    pub submit: bool,
    /// Whole-word, case-insensitive fixes applied to every transcript,
    /// longest phrase first.
    pub replace: Vec<(String, String)>,
}

/// Bindings that apply while a matching application has the focus.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub name: String,
    /// Application ids or window classes, normalised by `app_key`.
    apps: Vec<String>,
    bindings: HashMap<(Button, Gesture), Action>,
}

impl Profile {
    /// The applications it applies to (normalised by [`app_key`]).
    pub fn apps(&self) -> &[String] {
        &self.apps
    }

    /// The gestures it binds, by control and then gesture.
    pub fn bindings(&self) -> Vec<(Button, Gesture, &Action)> {
        let mut v: Vec<_> = self
            .bindings
            .iter()
            .map(|((b, g), a)| (*b, *g, a))
            .collect();
        v.sort_by_key(|(b, g, _)| (*b, *g));
        v
    }
}

/// Lower case, without a trailing `.desktop`, so `org.mozilla.firefox.desktop`,
/// `firefox` and `Firefox` compare as their ids.
pub fn app_key(app: &str) -> String {
    let a = app.trim().to_ascii_lowercase();
    a.strip_suffix(".desktop").map(str::to_owned).unwrap_or(a)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub gestures: Gestures,
    bindings: HashMap<(Button, Gesture), Action>,
    /// In config order (by name); the first that matches the focused
    /// application applies.
    profiles: Vec<Profile>,
    lights: HashMap<AgentState, StateLights>,
    pub sessions: Sessions,
    pub device: Device,
    pub voice: Voice,
    pub orca: Orca,
    pub updates: Updates,
    pub coding_agents: CodingAgents,
    hooks: HashMap<String, HashMap<String, HookOutcome>>,
}

impl Config {
    /// Built-in defaults only.
    pub fn builtin() -> Config {
        Config::parse(None).expect("built-in default config is valid")
    }

    /// Defaults overlaid with `user` (TOML text).
    pub fn parse(user: Option<&str>) -> Result<Config, String> {
        let mut base: Table = DEFAULT_TOML
            .parse()
            .map_err(|e| format!("built-in defaults: {e}"))?;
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
        let mut base: Table = DEFAULT_TOML
            .parse()
            .map_err(|e| format!("built-in defaults: {e}"))?;
        if let Some(text) = user {
            let over: Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
            merge(&mut base, over, &mut Vec::new());
        }
        toml::to_string(&base).map_err(|e| e.to_string())
    }

    /// The profile for the focused application, given as any of its names
    /// (application id, window class); the first profile listing one wins.
    pub fn profile_for(&self, names: &[&str]) -> Option<&Profile> {
        let keys: Vec<String> = names.iter().map(|n| app_key(n)).collect();
        self.profiles
            .iter()
            .find(|p| p.apps.iter().any(|a| keys.contains(a)))
    }

    pub fn profile_names(&self) -> impl Iterator<Item = &str> {
        self.profiles.iter().map(|p| p.name.as_str())
    }

    /// In config order: the first that matches the focused application
    /// applies.
    pub fn profiles(&self) -> &[Profile] {
        &self.profiles
    }

    /// This config with `profile`'s bindings laid over the base bindings
    /// (gestures the profile does not set keep their base binding).
    pub fn with_profile(&self, profile: &Profile) -> Config {
        let mut c = self.clone();
        for (k, a) in &profile.bindings {
            c.bindings.insert(*k, a.clone());
        }
        c
    }

    pub fn action(&self, control: Button, gesture: Gesture) -> &Action {
        self.bindings
            .get(&(control, gesture))
            .unwrap_or(&Action::None)
    }

    /// Whether a gesture has a binding (a bound `double` delays `tap`, a
    /// bound `hold` ends a press as a hold rather than a tap).
    pub fn is_bound(&self, control: Button, gesture: Gesture) -> bool {
        !matches!(self.action(control, gesture), Action::None)
    }

    /// Whether a press of `control` may start a recording, so capture should
    /// begin at key-down (before the gesture is known) to keep the first
    /// syllable.
    pub fn voice_starts_on(&self, control: Button) -> bool {
        [Gesture::Tap, Gesture::Double, Gesture::Hold]
            .iter()
            .any(|g| {
                matches!(
                    self.action(control, *g),
                    Action::Voice { .. } | Action::VoiceToggle { .. }
                )
            })
    }

    pub fn lights(&self, state: AgentState) -> StateLights {
        self.lights[&state]
    }

    /// Whether any state sets its own brightness: then agentallyd also
    /// writes the keypad's own brightness back in states that do not.
    pub fn brightness_managed(&self) -> bool {
        self.lights.values().any(|l| l.brightness.is_some())
    }

    /// Whether any state sets its own breathing speed: then agentallyd
    /// also writes the keypad's own speed back in states that do not.
    pub fn speed_managed(&self) -> bool {
        self.lights.values().any(|l| l.speed.is_some())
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

fn parse_bindings(
    raw: &BTreeMap<String, BTreeMap<String, Value>>,
    macros: &HashMap<String, Vec<Step>>,
    prefix: &str,
) -> Result<HashMap<(Button, Gesture), Action>, String> {
    let mut bindings = HashMap::new();
    for (control, gestures) in raw {
        let button = Button::parse(control).ok_or_else(|| {
            format!("{prefix}.{control}: unknown control (key1, key2, key3, knob)")
        })?;
        for (gname, value) in gestures {
            let at = format!("{prefix}.{control}.{gname}");
            let gesture = Gesture::parse(gname)
                .filter(|g| *g != Gesture::Release)
                .ok_or_else(|| format!("{at}: unknown gesture (tap, double, hold, left, right, press_left, press_right)"))?;
            if gesture.is_rotation() && button != Button::Knob {
                return Err(format!("{at}: only the knob turns"));
            }
            let action = parse_action(value, macros).map_err(|e| format!("{at}: {e}"))?;
            if matches!(action, Action::Hold { .. }) && gesture != Gesture::Hold {
                return Err(format!(
                    "{at}: {{ hold = … }} only works on the hold gesture"
                ));
            }
            if matches!(action, Action::Voice { .. }) && gesture != Gesture::Hold {
                return Err(format!("{at}: \"voice\" (push-to-talk) only works on the hold gesture; use \"voice_toggle\""));
            }
            if matches!(action, Action::VoiceToggle { .. })
                && !matches!(gesture, Gesture::Tap | Gesture::Double)
            {
                return Err(format!(
                    "{at}: \"voice_toggle\" only works on tap or double"
                ));
            }
            bindings.insert((button, gesture), action);
        }
    }
    Ok(bindings)
}

/// Recursive table merge. Binding values (`bindings.<control>.<gesture>`)
/// are replaced whole, so `{ command = … }` never mixes with a default
/// `{ hold = … }`.
fn merge(base: &mut Table, over: Table, path: &mut Vec<String>) {
    for (k, v) in over {
        let leaf = (path.len() == 2 && path[0] == "bindings")
            || (path.len() == 4 && path[0] == "profiles" && path[2] == "bindings");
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
    voice: RawVoice,
    orca: RawOrca,
    updates: RawUpdates,
    coding_agents: RawCodingAgents,
    hooks: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    macros: BTreeMap<String, Value>,
    #[serde(default)]
    profiles: BTreeMap<String, RawProfile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProfile {
    #[serde(rename = "match")]
    apps: Vec<String>,
    #[serde(default)]
    bindings: BTreeMap<String, BTreeMap<String, Value>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawVoice {
    source: String,
    capture: String,
    cancel: String,
    max_s: u64,
    min_ms: u64,
    silence_dbfs: f32,
    normalize: bool,
    language: String,
    prompt: String,
    timeout_s: u64,
    deliver: String,
    deliver_command: String,
    orca_cli: String,
    trailing_space: bool,
    submit: bool,
    stt: RawStt,
    #[serde(default)]
    replace: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStt {
    backend: String,
    url: String,
    model: String,
    api_key_env: String,
    command: String,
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
    brightness: Option<u8>,
    speed: Option<u8>,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawUpdates {
    check: bool,
    every_h: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCodingAgents {
    configure: BTreeMap<String, String>,
    fix: BTreeMap<String, String>,
}

/// One `[coding_agents.<table>]`: known agents only, blanks dropped.
fn models(table: &str, raw: BTreeMap<String, String>) -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    for (agent, model) in raw {
        if agentally_api::agents::by_id(&agent).is_none() {
            let known: Vec<&str> = agentally_api::agents::AGENTS.iter().map(|a| a.id).collect();
            return Err(format!(
                "coding_agents.{table}.{agent}: unknown coding agent ({})",
                known.join(", ")
            ));
        }
        let model = model.trim();
        if model.starts_with('-') {
            return Err(format!(
                "coding_agents.{table}.{agent}: {model:?} is not a model name"
            ));
        }
        if !model.is_empty() {
            out.insert(agent, model.to_owned());
        }
    }
    Ok(out)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOrca {
    poll_s: u64,
    cli: String,
    select_s: u64,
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
    untested_firmware: bool,
}

fn validate(t: Table) -> Result<Config, String> {
    let raw: Raw = Value::Table(t)
        .try_into()
        .map_err(|e: toml::de::Error| e.to_string())?;

    let g = &raw.gestures;
    if !(100..=5000).contains(&g.hold_ms) {
        return Err(format!(
            "gestures.hold_ms = {} (allowed 100-5000)",
            g.hold_ms
        ));
    }
    if !(50..=2000).contains(&g.double_tap_ms) {
        return Err(format!(
            "gestures.double_tap_ms = {} (allowed 50-2000)",
            g.double_tap_ms
        ));
    }
    if g.debounce_ms > 200 {
        return Err(format!(
            "gestures.debounce_ms = {} (allowed 0-200)",
            g.debounce_ms
        ));
    }

    let mut macros = HashMap::new();
    for (name, v) in &raw.macros {
        macros.insert(
            name.clone(),
            parse_steps(v).map_err(|e| format!("macros.{name}: {e}"))?,
        );
    }

    let bindings = parse_bindings(&raw.bindings, &macros, "bindings")?;
    let mut profiles = Vec::new();
    for (name, p) in &raw.profiles {
        let at = format!("profiles.{name}");
        let apps: Vec<String> = p
            .apps
            .iter()
            .map(|a| app_key(a))
            .filter(|a| !a.is_empty())
            .collect();
        if apps.is_empty() {
            return Err(format!(
                "{at}.match: list at least one application (e.g. [\"firefox\"])"
            ));
        }
        let bindings = parse_bindings(&p.bindings, &macros, &format!("{at}.bindings"))?;
        profiles.push(Profile {
            name: name.clone(),
            apps,
            bindings,
        });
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
                brightness: match l.brightness {
                    Some(b) if b > BRIGHTNESS_MAX => {
                        return Err(format!(
                            "lights.{name}.brightness = {b} (0 to {BRIGHTNESS_MAX})"
                        ))
                    }
                    b => b,
                },
                speed: match l.speed {
                    Some(v) if !(SPEED_MIN..=SPEED_MAX).contains(&v) => {
                        return Err(format!(
                            "lights.{name}.speed = {v} ({SPEED_MIN} to {SPEED_MAX})"
                        ))
                    }
                    v => v,
                },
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
                "settle" => HookOutcome::Settle,
                s => HookOutcome::State(AgentState::parse(s).ok_or_else(|| {
                    format!(
                        "hooks.{agent}.{event} = {s:?} (a state, \"end\", \"settle\" or \"ignore\")"
                    )
                })?),
            };
            m.insert(event.clone(), outcome);
        }
        hooks.insert(agent.clone(), m);
    }

    let voice = validate_voice(&raw.voice)?;
    let tables = std::iter::once(("bindings".to_owned(), &bindings)).chain(
        profiles
            .iter()
            .map(|p| (format!("profiles.{}.bindings", p.name), &p.bindings)),
    );
    for (at, table) in tables {
        for ((b, g), action) in table {
            if let Action::Voice { deliver: Some(m) } | Action::VoiceToggle { deliver: Some(m) } =
                action
            {
                voice
                    .delivering(*m)
                    .map_err(|e| format!("{at}.{}.{}: {e}", b.name(), g.name()))?;
            }
        }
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
        profiles,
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
            untested_firmware: raw.device.untested_firmware,
        },
        orca: Orca {
            poll: (raw.orca.poll_s > 0).then(|| secs(raw.orca.poll_s.max(2))),
            cli: Some(raw.orca.cli.trim().to_owned())
                .filter(|c| !c.is_empty())
                .or_else(|| voice.orca_cli.clone()),
            select: secs(raw.orca.select_s.max(1)),
        },
        updates: Updates {
            check: raw
                .updates
                .check
                .then(|| secs(raw.updates.every_h.clamp(1, 24 * 365) * 3600)),
        },
        coding_agents: CodingAgents {
            configure: models("configure", raw.coding_agents.configure)?,
            fix: models("fix", raw.coding_agents.fix)?,
        },
        voice,
        hooks,
    })
}

fn resolve_deliver(
    mode: DeliverMode,
    command: &Option<String>,
    orca_cli: &Option<String>,
) -> Result<Deliver, String> {
    Ok(match mode {
        DeliverMode::Type => Deliver::Type,
        DeliverMode::Orca => Deliver::Orca {
            cli: orca_cli.clone(),
        },
        DeliverMode::Command => {
            Deliver::Command(command.clone().ok_or("needs voice.deliver_command")?)
        }
    })
}

impl Voice {
    /// These settings with delivery switched to `mode`.
    pub fn delivering(&self, mode: DeliverMode) -> Result<Voice, String> {
        let deliver = resolve_deliver(mode, &self.deliver_command, &self.orca_cli)
            .map_err(|e| format!("deliver = \"command\" {e}"))?;
        Ok(Voice {
            deliver,
            deliver_mode: mode,
            ..self.clone()
        })
    }
}

fn validate_voice(v: &RawVoice) -> Result<Voice, String> {
    let opt = |s: &str| (!s.trim().is_empty()).then(|| s.trim().to_owned());
    let source = match v.source.trim() {
        "" | "auto" => None,
        s => Some(s.to_owned()),
    };
    let cancel =
        match v.cancel.as_str() {
            "" | "none" => None,
            c => Some(Button::parse(c).ok_or_else(|| {
                format!("voice.cancel = {c:?} (key1, key2, key3, knob or \"none\")")
            })?),
        };
    if !(1..=600).contains(&v.max_s) {
        return Err(format!("voice.max_s = {} (allowed 1-600)", v.max_s));
    }
    if v.min_ms > 5000 {
        return Err(format!("voice.min_ms = {} (allowed 0-5000)", v.min_ms));
    }
    if !(-100.0..=0.0).contains(&v.silence_dbfs) {
        return Err(format!(
            "voice.silence_dbfs = {} (allowed -100 to 0)",
            v.silence_dbfs
        ));
    }
    if !(1..=600).contains(&v.timeout_s) {
        return Err(format!("voice.timeout_s = {} (allowed 1-600)", v.timeout_s));
    }
    let deliver_mode = DeliverMode::parse(&v.deliver).ok_or_else(|| {
        format!(
            "voice.deliver = {:?} (\"type\", \"orca\" or \"command\")",
            v.deliver
        )
    })?;
    let deliver_command = opt(&v.deliver_command);
    let orca_cli = opt(&v.orca_cli);
    let deliver = resolve_deliver(deliver_mode, &deliver_command, &orca_cli)
        .map_err(|e| format!("voice.deliver = \"command\" {e}"))?;
    let s = &v.stt;
    let stt = match s.backend.as_str() {
        "http" => {
            let url = s.url.trim();
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err(format!(
                    "voice.stt.url = {url:?} (must start with http:// or https://)"
                ));
            }
            Stt::Http {
                url: url.to_owned(),
                model: s.model.clone(),
                api_key_env: opt(&s.api_key_env),
            }
        }
        "command" => Stt::Command(
            opt(&s.command).ok_or("voice.stt.backend = \"command\" needs voice.stt.command")?,
        ),
        b => {
            return Err(format!(
                "voice.stt.backend = {b:?} (\"http\" or \"command\")"
            ))
        }
    };
    Ok(Voice {
        source,
        capture: opt(&v.capture),
        cancel,
        max_duration: Duration::from_secs(v.max_s),
        min_duration: Duration::from_millis(v.min_ms),
        silence_dbfs: v.silence_dbfs,
        normalize: v.normalize,
        stt,
        language: opt(&v.language).filter(|l| l != "auto"),
        prompt: opt(&v.prompt),
        timeout: Duration::from_secs(v.timeout_s),
        deliver,
        deliver_mode,
        deliver_command,
        orca_cli,
        trailing_space: v.trailing_space,
        submit: v.submit,
        replace: {
            let mut r: Vec<(String, String)> = Vec::new();
            for (from, to) in &v.replace {
                let from = from.trim();
                if from.is_empty() {
                    return Err("voice.replace: empty phrase".into());
                }
                r.push((from.to_owned(), to.clone()));
            }
            r.sort_by_key(|(f, _)| std::cmp::Reverse(f.chars().count()));
            r
        },
    })
}

/// A macro: a list of steps. A string is a shortcut; tables are
/// `{ text = … }`, `{ command = … }`, `{ wait_ms = … }` or `{ keys = … }`.
fn parse_steps(v: &Value) -> Result<Vec<Step>, String> {
    let list = v.as_array().ok_or("a macro is a list of steps")?;
    let mut steps = Vec::new();
    for (i, s) in list.iter().enumerate() {
        let at = |e: String| format!("step {}: {e}", i + 1);
        match s {
            Value::String(k) => steps.push(Step::Keys(keys::parse_combo(k).map_err(at)?)),
            Value::Table(t) if t.len() == 1 => {
                let (k, x) = t.iter().next().unwrap();
                match k.as_str() {
                    "text" => {
                        let s = x
                            .as_str()
                            .ok_or_else(|| at("text must be a string".into()))?;
                        if let Some(c) = s.chars().find(|c| keys::char_key(*c).is_none()) {
                            return Err(at(format!("text contains {c:?}, which cannot be typed (US layout, ASCII only)")));
                        }
                        steps.push(Step::Text(s.to_owned()));
                    }
                    "command" => steps.push(Step::Command(
                        x.as_str()
                            .ok_or_else(|| at("command must be a string".into()))?
                            .to_owned(),
                    )),
                    "wait_ms" => {
                        let ms = x.as_integer().filter(|n| (1..=10_000).contains(n));
                        let ms = ms.ok_or_else(|| at("wait_ms must be 1 to 10000".into()))?;
                        steps.push(Step::Wait(Duration::from_millis(ms as u64)));
                    }
                    "keys" => {
                        let list: Vec<&Value> = match x {
                            Value::Array(a) => a.iter().collect(),
                            other => vec![other],
                        };
                        for k in list {
                            let k = k
                                .as_str()
                                .ok_or_else(|| at("keys must be strings".into()))?;
                            steps.push(Step::Keys(keys::parse_combo(k).map_err(at)?));
                        }
                    }
                    other => {
                        return Err(at(format!(
                            "unknown step {other:?} (text, command, wait_ms, keys)"
                        )))
                    }
                }
            }
            _ => {
                return Err(at(
                    "a step is a shortcut string or one of { text | command | wait_ms | keys = … }"
                        .into(),
                ))
            }
        }
    }
    if steps.is_empty() {
        return Err("no steps".into());
    }
    if steps.len() > MACRO_STEPS {
        return Err(format!("{} steps; at most {MACRO_STEPS}", steps.len()));
    }
    let wait: Duration = steps
        .iter()
        .map(|s| {
            if let Step::Wait(d) = s {
                *d
            } else {
                Duration::ZERO
            }
        })
        .sum();
    if wait > MACRO_WAIT {
        return Err(format!(
            "waits add up to {} ms; at most {} ms",
            wait.as_millis(),
            MACRO_WAIT.as_millis()
        ));
    }
    Ok(steps)
}

fn parse_action(v: &Value, macros: &HashMap<String, Vec<Step>>) -> Result<Action, String> {
    match v {
        Value::String(s) if s == "none" => Ok(Action::None),
        Value::String(s) if s == "ack" => Ok(Action::Ack),
        Value::String(s) if s == "voice" => Ok(Action::Voice { deliver: None }),
        Value::String(s) if s == "voice_toggle" => Ok(Action::VoiceToggle { deliver: None }),
        Value::String(s) if s == "voice_deliver_toggle" => Ok(Action::VoiceDeliverToggle),
        Value::String(s) if s == "orca_next" => Ok(Action::OrcaNext),
        Value::String(s) if s == "voice_submit" => Ok(Action::VoiceSubmit),
        Value::String(s) => Ok(Action::Keys(vec![keys::parse_combo(s)?])),
        Value::Table(t) => {
            let only = |name: &str, allowed: &[&str]| -> Result<(), String> {
                match t.keys().find(|k| !allowed.contains(&k.as_str())) {
                    Some(k) => Err(format!("unexpected {k:?} next to {name:?}")),
                    None => Ok(()),
                }
            };
            if let Some(m) = t.get("macro") {
                only("macro", &["macro"])?;
                return match m {
                    Value::String(name) => macros
                        .get(name)
                        .cloned()
                        .map(Action::Macro)
                        .ok_or_else(|| format!("no macro {name:?} in [macros]")),
                    steps => Ok(Action::Macro(parse_steps(steps)?)),
                };
            }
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
            } else if let Some(x) = t.get("voice") {
                only("voice", &["voice", "deliver"])?;
                let deliver = match t.get("deliver") {
                    None => None,
                    Some(Value::String(d)) => Some(
                        DeliverMode::parse(d).ok_or_else(|| format!("deliver = {d:?} (\"type\", \"orca\" or \"command\")"))?,
                    ),
                    Some(_) => return Err("deliver must be a string".into()),
                };
                match x.as_str() {
                    Some("hold") => Ok(Action::Voice { deliver }),
                    Some("toggle") => Ok(Action::VoiceToggle { deliver }),
                    _ => Err("voice must be \"hold\" (push-to-talk) or \"toggle\" (hands-free)".into()),
                }
            } else {
                Err("expected one of keys, text, command, scroll, hold, voice".into())
            }
        }
        _ => Err("expected a string (\"none\", \"ack\", \"voice\", \"voice_toggle\", \"voice_submit\", \"voice_deliver_toggle\", a shortcut) or a table".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_per_coding_agent_with_one_for_fixing() {
        let c = Config::builtin();
        assert_eq!(c.coding_agents.model("claude", false), None);
        assert_eq!(c.coding_agents.model("claude", true), None);
        let c = Config::parse(Some(
            "[coding_agents.configure]\nclaude = \"sonnet\"\npi = \"area51/qwen3.8-flash-next\"\n\
             [coding_agents.fix]\nclaude = \" opus \"\n",
        ))
        .unwrap();
        assert_eq!(c.coding_agents.model("claude", false), Some("sonnet"));
        assert_eq!(c.coding_agents.model("claude", true), Some("opus"));
        // No fix model: the configure one.
        assert_eq!(
            c.coding_agents.model("pi", true),
            Some("area51/qwen3.8-flash-next")
        );
        assert_eq!(c.coding_agents.model("codex", true), None);
        let e = Config::parse(Some("[coding_agents.fix]\nclaud = \"opus\"\n")).unwrap_err();
        assert!(
            e.contains("coding_agents.fix.claud: unknown coding agent (claude, codex"),
            "{e}"
        );
        let e = Config::parse(Some(
            "[coding_agents.configure]\nclaude = \"--dangerously\"\n",
        ))
        .unwrap_err();
        assert!(e.contains("is not a model name"), "{e}");
    }

    #[test]
    fn the_starter_file_is_the_defaults_and_is_never_overwritten() {
        let text = starter_toml();
        assert!(text.contains(AGENT_PROMPT));
        let c = Config::parse(Some(&text)).unwrap();
        assert_eq!(
            Config::effective_toml(Some(&text)).unwrap(),
            Config::effective_toml(None).unwrap()
        );
        assert!(c.lights(AgentState::Working).speed.is_none());

        let dir = std::env::temp_dir().join(format!("agentally-starter-{}", std::process::id()));
        let path = dir.join("sub").join("config.toml");
        assert!(create_starter(&path).unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        std::fs::write(&path, "[gestures]\nhold_ms = 600\n").unwrap();
        assert!(!create_starter(&path).unwrap());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[gestures]\nhold_ms = 600\n"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn state_speed_is_optional_and_checked() {
        let c = Config::parse(Some("[lights.waiting]\nspeed = 6\n")).unwrap();
        assert_eq!(c.lights(AgentState::Waiting).speed, Some(6));
        assert_eq!(c.lights(AgentState::Working).speed, None);
        assert!(c.speed_managed());
        assert!(!Config::parse(None).unwrap().speed_managed());
        for bad in ["0", "7"] {
            let e = Config::parse(Some(&format!("[lights.idle]\nspeed = {bad}\n"))).unwrap_err();
            assert!(
                e.contains(&format!("lights.idle.speed = {bad} (1 to 6)")),
                "{e}"
            );
        }
    }

    #[test]
    fn state_brightness_is_optional_and_checked() {
        let c = Config::parse(Some("[lights.working]\nbrightness = 3\n")).unwrap();
        assert_eq!(c.lights(AgentState::Working).brightness, Some(3));
        assert_eq!(c.lights(AgentState::Working).pattern, [0, 0, 0, 2]);
        assert_eq!(c.lights(AgentState::Waiting).brightness, None);
        assert!(c.brightness_managed());
        let e = Config::parse(Some("[lights.idle]\nbrightness = 21\n")).unwrap_err();
        assert!(e.contains("lights.idle.brightness = 21"), "{e}");
    }

    #[test]
    fn old_directories_move_once_and_leave_a_link() {
        let base = std::env::temp_dir().join(format!("agentally-migrate-{}", std::process::id()));
        fs_reset(&base);
        std::fs::create_dir_all(base.join("vibekey")).unwrap();
        std::fs::write(base.join("vibekey/config.toml"), "x").unwrap();
        assert!(migrate_dir(&base).unwrap().starts_with("moved"));
        assert_eq!(
            std::fs::read_to_string(base.join("agentally/config.toml")).unwrap(),
            "x"
        );
        // The old path still works, and a second run does nothing.
        assert_eq!(
            std::fs::read_to_string(base.join("vibekey/config.toml")).unwrap(),
            "x"
        );
        assert_eq!(migrate_dir(&base), None);
        // Both present: nothing is touched.
        fs_reset(&base);
        std::fs::create_dir_all(base.join("vibekey")).unwrap();
        std::fs::create_dir_all(base.join("agentally")).unwrap();
        assert_eq!(migrate_dir(&base), None);
        assert!(std::fs::symlink_metadata(base.join("vibekey"))
            .unwrap()
            .is_dir());
        std::fs::remove_dir_all(&base).unwrap();
    }

    fn fs_reset(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
    }

    #[test]
    fn profiles_override_bindings_for_matching_apps() {
        let c = Config::parse(Some(
            "[profiles.browser]\nmatch = [\"firefox\", \"org.mozilla.firefox.desktop\"]\n\
             [profiles.browser.bindings.knob]\nleft = \"Ctrl+Shift+Tab\"\nright = \"Ctrl+Tab\"\n\
             [profiles.terminal]\nmatch = [\"Orca\"]\n[profiles.terminal.bindings.key3]\ntap = \"Ctrl+C\"\n",
        ))
        .unwrap();
        assert_eq!(
            c.profile_names().collect::<Vec<_>>(),
            ["browser", "terminal"]
        );
        // Matched by window class or application id, any case, with or without .desktop.
        assert_eq!(c.profile_for(&["Firefox"]).unwrap().name, "browser");
        assert_eq!(
            c.profile_for(&["x", "org.mozilla.firefox"]).unwrap().name,
            "browser"
        );
        assert_eq!(c.profile_for(&["orca"]).unwrap().name, "terminal");
        assert!(c.profile_for(&["gedit"]).is_none());
        let b = c.with_profile(c.profile_for(&["firefox"]).unwrap());
        assert_eq!(
            b.action(Button::Knob, Gesture::Right),
            &Action::Keys(vec![keys::parse_combo("Ctrl+Tab").unwrap()])
        );
        // Gestures the profile leaves alone keep their base binding.
        assert_eq!(b.action(Button::Knob, Gesture::Tap), &Action::OrcaNext);
        assert_eq!(
            b.action(Button::Key3, Gesture::Tap),
            c.action(Button::Key3, Gesture::Tap)
        );
        // The base config is untouched.
        assert_eq!(
            c.action(Button::Knob, Gesture::Right),
            &Action::Keys(vec![keys::parse_combo("Down").unwrap()])
        );
    }

    #[test]
    fn profile_errors_name_the_profile() {
        let err = |s: &str| Config::parse(Some(s)).unwrap_err();
        assert!(err("[profiles.p]\nmatch = []\n").contains("profiles.p.match"));
        assert!(
            err("[profiles.p]\nmatch = [\"a\"]\n[profiles.p.bindings.key1]\nleft = \"a\"\n")
                .contains("profiles.p.bindings.key1.left")
        );
        assert!(err("[profiles.p]\nmatch = [\"a\"]\nbindigns = {}\n").contains("bindigns"));
    }

    #[test]
    fn builtin_defaults_are_valid_and_match_docs() {
        let c = Config::builtin();
        assert_eq!(c.action(Button::Key2, Gesture::Tap), &Action::VoiceSubmit);
        assert_eq!(
            c.action(Button::Key3, Gesture::Tap),
            &Action::Keys(vec![keys::parse_combo("Escape").unwrap()])
        );
        assert_eq!(
            c.action(Button::Knob, Gesture::Right),
            &Action::Keys(vec![keys::parse_combo("Down").unwrap()])
        );
        assert!(!c.is_bound(Button::Key1, Gesture::Tap));
        assert_eq!(
            c.action(Button::Key1, Gesture::Hold),
            &Action::Voice { deliver: None }
        );
        assert_eq!(
            c.action(Button::Key1, Gesture::Double),
            &Action::VoiceToggle { deliver: None }
        );
        assert_eq!(
            c.action(Button::Knob, Gesture::Double),
            &Action::VoiceDeliverToggle
        );
        assert_eq!(c.action(Button::Knob, Gesture::Tap), &Action::OrcaNext);
        assert_eq!(c.orca.poll, Some(Duration::from_secs(5)));
        assert_eq!(c.voice.deliver_mode, DeliverMode::Type);
        assert_eq!(
            c.voice.delivering(DeliverMode::Orca).unwrap().deliver,
            Deliver::Orca { cli: None }
        );
        assert!(c.voice.delivering(DeliverMode::Command).is_err());
        assert_eq!(c.action(Button::Key2, Gesture::Hold), &Action::VoiceSubmit);
        assert!(c.voice_starts_on(Button::Key1));
        assert!(!c.voice_starts_on(Button::Key2));
        assert_eq!(c.voice.cancel, Some(Button::Key3));
        assert_eq!(c.voice.deliver, Deliver::Type);
        assert!(
            matches!(&c.voice.stt, Stt::Http { url, .. } if url.ends_with("/v1/audio/transcriptions"))
        );
        assert_eq!(
            c.lights(AgentState::Waiting),
            StateLights {
                pattern: [0, 2, 2, 2],
                steady: true,
                brightness: None,
                speed: None,
            }
        );
        assert!(!c.brightness_managed());
        assert_eq!(
            c.lights(AgentState::Idle),
            StateLights {
                pattern: [0, 0, 0, 1],
                steady: false,
                brightness: None,
                speed: None,
            }
        );
        assert_eq!(
            c.hook("claude", "Stop", None),
            HookOutcome::State(AgentState::Done)
        );
        assert_eq!(
            c.hook("claude", "Notification", Some("auth_success")),
            HookOutcome::Ignore
        );
        assert_eq!(
            c.hook("claude", "Notification", Some("idle_prompt")),
            HookOutcome::Ignore
        );
        assert_eq!(
            c.hook("claude", "Notification", Some("permission_prompt")),
            HookOutcome::State(AgentState::Waiting)
        );
        assert_eq!(c.hook("claude", "SessionEnd", None), HookOutcome::End);
        assert_eq!(c.hook("claude", "SubagentStop", None), HookOutcome::Ignore);
        assert_eq!(
            c.hook("codex", "Stop", None),
            HookOutcome::State(AgentState::Done)
        );
        assert_eq!(
            c.hook("codex", "PermissionRequest", None),
            HookOutcome::State(AgentState::Waiting)
        );
        assert_eq!(c.hook("codex", "SubagentStop", None), HookOutcome::Ignore);
        assert_eq!(c.hook("gemini", "Stop", None), HookOutcome::Ignore);
        assert_eq!(
            c.hook("pi", "agent_settled", Some("completed")),
            HookOutcome::State(AgentState::Done)
        );
        assert_eq!(
            c.hook("pi", "agent_settled", Some("aborted")),
            HookOutcome::State(AgentState::Idle)
        );
        assert_eq!(c.hook("pi", "session_shutdown", None), HookOutcome::End);
        assert_eq!(
            c.hook("gemini", "AfterAgent", None),
            HookOutcome::State(AgentState::Done)
        );
        assert_eq!(
            c.hook("qwen", "StopFailure", None),
            HookOutcome::State(AgentState::Error)
        );
        assert_eq!(
            c.hook("droid", "Notification", Some("idle_prompt")),
            HookOutcome::Settle
        );
        assert_eq!(
            c.hook("copilot", "Notification", Some("shell_completed")),
            HookOutcome::Ignore
        );
        assert_eq!(
            c.hook("copilot", "Notification", Some("permission_prompt")),
            HookOutcome::State(AgentState::Waiting)
        );
        assert_eq!(
            c.hook("copilot", "ErrorOccurred", Some("recoverable")),
            HookOutcome::Ignore
        );
        assert_eq!(
            c.hook("copilot", "ErrorOccurred", Some("fatal")),
            HookOutcome::State(AgentState::Error)
        );
        assert_eq!(
            c.hook("opencode", "turn_end", Some("aborted")),
            HookOutcome::State(AgentState::Idle)
        );
        assert_eq!(c.hook("opencode", "session_end", None), HookOutcome::End);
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
            &Action::Hold {
                combo: keys::parse_combo("F13").unwrap(),
                listening: true
            }
        );
        assert!(matches!(c.action(Button::Key2, Gesture::Tap), Action::Keys(k) if k.len() == 2));
        // Untouched defaults survive.
        assert!(c.is_bound(Button::Key3, Gesture::Tap));
        assert_eq!(c.lights(AgentState::Done).pattern, [0, 1, 0, 0]);
        assert_eq!(
            c.hook("codex", "stop", None),
            HookOutcome::State(AgentState::Done)
        );
        assert_eq!(
            c.hook("claude", "Stop", None),
            HookOutcome::State(AgentState::Done)
        );
        assert_eq!(c.device.idle_handoff, None);
    }

    #[test]
    fn per_gesture_delivery() {
        let c = Config::parse(Some(
            "[bindings.key1]\nhold = { voice = \"hold\", deliver = \"orca\" }\ndouble = { voice = \"toggle\", deliver = \"type\" }\n",
        ))
        .unwrap();
        assert_eq!(
            c.action(Button::Key1, Gesture::Hold),
            &Action::Voice {
                deliver: Some(DeliverMode::Orca)
            }
        );
        assert_eq!(
            c.action(Button::Key1, Gesture::Double),
            &Action::VoiceToggle {
                deliver: Some(DeliverMode::Type)
            }
        );
        assert!(c.voice_starts_on(Button::Key1));
    }

    #[test]
    fn macros_named_and_inline() {
        let c = Config::parse(Some(
            r#"
[macros]
ask = ["Ctrl+U", { text = "status?" }, { wait_ms = 250 }, { keys = ["End", "Return"] }, { command = "true" }]
[bindings.key3]
double = { macro = "ask" }
[bindings.knob]
hold = { macro = ["Ctrl+L", { text = "hi" }] }
"#,
        ))
        .unwrap();
        let Action::Macro(steps) = c.action(Button::Key3, Gesture::Double) else {
            panic!("not a macro")
        };
        assert_eq!(steps.len(), 6);
        assert_eq!(steps[1], Step::Text("status?".into()));
        assert_eq!(steps[2], Step::Wait(Duration::from_millis(250)));
        assert_eq!(steps[5], Step::Command("true".into()));
        assert!(matches!(c.action(Button::Knob, Gesture::Hold), Action::Macro(s) if s.len() == 2));

        let err = |toml: &str| Config::parse(Some(toml)).unwrap_err();
        assert!(
            err("[bindings.key3]\ndouble = { macro = \"nope\" }\n").contains("no macro \"nope\"")
        );
        assert!(
            err("[macros]\nm = [{ wait_ms = 6000 }, { wait_ms = 6000 }]\n")
                .contains("at most 10000 ms")
        );
        assert!(err("[macros]\nm = [{ wait_ms = 0 }]\n").contains("macros.m: step 1"));
        assert!(err("[macros]\nm = [{ sleep = 5 }]\n").contains("unknown step \"sleep\""));
        assert!(err("[macros]\nm = []\n").contains("no steps"));
        assert!(err("[macros]\nm = [{ text = \"é\" }]\n").contains("cannot be typed"));
    }

    #[test]
    fn binding_replaces_whole_action() {
        let c = Config::parse(Some("[bindings.key1]\nhold = { command = \"true\" }\n"));
        assert!(c.is_ok());
        let c = Config::parse(Some("[bindings.key1]\nhold = { hold = \"F13\" }\n")).unwrap();
        let c2 =
            Config::effective_toml(Some("[bindings.key1]\nhold = { command = \"x\" }\n")).unwrap();
        assert!(!c2.contains("F13"));
        assert!(matches!(
            c.action(Button::Key1, Gesture::Hold),
            Action::Hold { .. }
        ));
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
        assert!(err("[bindings.key2]\ntap = \"voice\"").contains("push-to-talk"));
        assert!(err("[bindings.key2]\nhold = \"voice_toggle\"").contains("tap or double"));
        assert!(err("[voice]\ndeliver = \"command\"").contains("deliver_command"));
        assert!(err("[voice.stt]\nurl = \"localhost:1\"").contains("voice.stt.url"));
        assert!(err("[voice]\ncancel = \"key9\"").contains("voice.cancel"));
        assert!(err("[bindings.key1]\nhold = { voice = \"push\" }").contains("hold"));
        assert!(
            err("[bindings.key1]\nhold = { voice = \"hold\", deliver = \"paste\" }")
                .contains("deliver")
        );
        assert!(err("[bindings.key1]\ntap = { voice = \"hold\" }").contains("push-to-talk"));
        assert!(
            err("[bindings.key1]\nhold = { voice = \"hold\", deliver = \"command\" }")
                .contains("deliver_command")
        );
        assert!(err("not toml [").contains("expected") || !err("not toml [").is_empty());
    }
}
