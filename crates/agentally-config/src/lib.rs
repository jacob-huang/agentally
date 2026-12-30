//! agentally configuration: built-in defaults (`default.toml`) overlaid with
//! the user's `config.toml`, validated into [`Config`].

pub mod keys;
mod layout;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use agentally_api::devices::{self, AU05};
use agentally_api::{AgentState, Gesture, BRIGHTNESS_MAX, SPEED_MAX, SPEED_MIN};
use serde::Deserialize;
use toml::{Table, Value};

pub use keys::Combo;
pub use layout::Layout;

/// The built-in defaults, with comments: also the template for `config init`.
pub const DEFAULT_TOML: &str = include_str!("../default.toml");

/// The one line a user gives their coding agent to get started (README,
/// `agentally setup`, the starter file).
pub const AGENT_PROMPT: &str =
    "Run `agentally config guide` and help me set up my Ulanzi Vibekey AU05 keypad.";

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
    /// By device id; only the devices it binds something on.
    layouts: BTreeMap<&'static str, Layout>,
}

impl Profile {
    /// The applications it applies to (normalised by [`app_key`]).
    pub fn apps(&self) -> &[String] {
        &self.apps
    }

    /// The gestures it binds on `device`, by control and then gesture.
    pub fn bindings(&self, device: &str) -> Vec<(&'static str, Gesture, &Action)> {
        self.layouts
            .get(device)
            .map(Layout::bindings)
            .unwrap_or_default()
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
    /// By device id: every device in the catalog.
    layouts: BTreeMap<&'static str, Layout>,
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
            let mut over: Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
            layout::canonicalize_au05(&mut over)?;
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
            let mut over: Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
            layout::canonicalize_au05(&mut over)?;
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

    /// This config with `profile`'s bindings laid over the base bindings,
    /// device by device (gestures the profile does not set keep their base
    /// binding).
    pub fn with_profile(&self, profile: &Profile) -> Config {
        let mut c = self.clone();
        for (device, over) in &profile.layouts {
            if let Some(l) = c.layouts.get_mut(device) {
                l.overlay(over);
            }
        }
        c
    }

    /// The layout of the device with this id (from
    /// `agentally_api::devices`); an unknown id gets an empty one.
    pub fn layout(&self, device: &str) -> &Layout {
        self.layouts.get(device).unwrap_or(&layout::EMPTY)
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

/// Recursive table merge. Binding values (`bindings.<control>.<gesture>`,
/// `devices.<id>.bindings.<control>.<gesture>` and their profile forms) are
/// replaced whole, so `{ command = … }` never mixes with a default
/// `{ hold = … }`.
fn merge(base: &mut Table, over: Table, path: &mut Vec<String>) {
    for (k, v) in over {
        let p = |i: usize, s: &str| path[i] == s;
        let leaf = match path.len() {
            2 => p(0, "bindings"),
            4 => (p(0, "profiles") && p(2, "bindings")) || (p(0, "devices") && p(2, "bindings")),
            6 => p(0, "profiles") && p(2, "devices") && p(4, "bindings"),
            _ => false,
        };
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
    #[serde(default)]
    devices: BTreeMap<String, RawDeviceTables>,
}

/// `[devices.<id>]`. The user's `devices.au05` has been moved to the legacy
/// tables by `canonicalize_au05` by now.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDeviceTables {
    #[serde(default)]
    bindings: BTreeMap<String, BTreeMap<String, Value>>,
    voice_cancel: Option<String>,
    lights: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProfileDevice {
    #[serde(default)]
    bindings: BTreeMap<String, BTreeMap<String, Value>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProfile {
    #[serde(rename = "match")]
    apps: Vec<String>,
    #[serde(default)]
    bindings: BTreeMap<String, BTreeMap<String, Value>>,
    #[serde(default)]
    devices: BTreeMap<String, RawProfileDevice>,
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

    let mut layouts = BTreeMap::new();
    let mut au05 = layout::parse_layout(&AU05, &raw.bindings, &macros, "bindings")?;
    au05.set_voice_cancel(layout::parse_cancel(
        &AU05,
        &raw.voice.cancel,
        "voice.cancel",
    )?);
    layouts.insert(AU05.id, au05);
    for (id, d) in &raw.devices {
        let at = format!("devices.{id}");
        let kind = layout::device(id, &at)?;
        if kind.id == AU05.id {
            // canonicalize_au05 moved the user's devices.au05 tables to the
            // legacy ones, read above.
            continue;
        }
        if d.lights.is_some() && !kind.lights {
            return Err(format!("{at}.lights: the {} has no lights", kind.name));
        }
        let mut l = layout::parse_layout(kind, &d.bindings, &macros, &format!("{at}.bindings"))?;
        if let Some(c) = &d.voice_cancel {
            l.set_voice_cancel(layout::parse_cancel(
                kind,
                c,
                &format!("{at}.voice_cancel"),
            )?);
        }
        layouts.insert(kind.id, l);
    }
    for kind in devices::ALL {
        layouts.entry(kind.id).or_insert_with(|| Layout::new(kind));
    }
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
        let mut layouts = BTreeMap::new();
        if !p.bindings.is_empty() {
            let l = layout::parse_layout(&AU05, &p.bindings, &macros, &format!("{at}.bindings"))?;
            layouts.insert(AU05.id, l);
        }
        for (id, d) in &p.devices {
            let dat = format!("{at}.devices.{id}");
            let kind = layout::device(id, &dat)?;
            // The AU05's were moved to profiles.<n>.bindings, read above.
            if kind.id == AU05.id || d.bindings.is_empty() {
                continue;
            }
            let l = layout::parse_layout(kind, &d.bindings, &macros, &format!("{dat}.bindings"))?;
            layouts.insert(kind.id, l);
        }
        profiles.push(Profile {
            name: name.clone(),
            apps,
            layouts,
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
    let tables = layouts.iter().map(|(d, l)| (None, d, l)).chain(
        profiles
            .iter()
            .flat_map(|p| p.layouts.iter().map(|(d, l)| (Some(p.name.as_str()), d, l))),
    );
    for (profile, device, layout) in tables {
        for (c, g, action) in layout.bindings() {
            if let Action::Voice { deliver: Some(m) } | Action::VoiceToggle { deliver: Some(m) } =
                action
            {
                voice.delivering(*m).map_err(|e| {
                    let at = layout::bindings_at(profile, device);
                    format!("{at}.{c}.{}: {e}", g.name())
                })?;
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
        layouts,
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
            b.layout("au05").action("knob", Gesture::Right),
            &Action::Keys(vec![keys::parse_combo("Ctrl+Tab").unwrap()])
        );
        // Gestures the profile leaves alone keep their base binding.
        assert_eq!(
            b.layout("au05").action("knob", Gesture::Tap),
            &Action::OrcaNext
        );
        assert_eq!(
            b.layout("au05").action("key3", Gesture::Tap),
            c.layout("au05").action("key3", Gesture::Tap)
        );
        // The base config is untouched.
        assert_eq!(
            c.layout("au05").action("knob", Gesture::Right),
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
        assert_eq!(
            c.layout("au05").action("key2", Gesture::Tap),
            &Action::VoiceSubmit
        );
        assert_eq!(
            c.layout("au05").action("key3", Gesture::Tap),
            &Action::Keys(vec![keys::parse_combo("Escape").unwrap()])
        );
        assert_eq!(
            c.layout("au05").action("knob", Gesture::Right),
            &Action::Keys(vec![keys::parse_combo("Down").unwrap()])
        );
        assert!(!c.layout("au05").is_bound("key1", Gesture::Tap));
        assert_eq!(
            c.layout("au05").action("key1", Gesture::Hold),
            &Action::Voice { deliver: None }
        );
        assert_eq!(
            c.layout("au05").action("key1", Gesture::Double),
            &Action::VoiceToggle { deliver: None }
        );
        assert_eq!(
            c.layout("au05").action("knob", Gesture::Double),
            &Action::VoiceDeliverToggle
        );
        assert_eq!(
            c.layout("au05").action("knob", Gesture::Tap),
            &Action::OrcaNext
        );
        assert_eq!(c.orca.poll, Some(Duration::from_secs(5)));
        assert_eq!(c.voice.deliver_mode, DeliverMode::Type);
        assert_eq!(
            c.voice.delivering(DeliverMode::Orca).unwrap().deliver,
            Deliver::Orca { cli: None }
        );
        assert!(c.voice.delivering(DeliverMode::Command).is_err());
        assert_eq!(
            c.layout("au05").action("key2", Gesture::Hold),
            &Action::VoiceSubmit
        );
        assert!(c.layout("au05").voice_starts_on("key1"));
        assert!(!c.layout("au05").voice_starts_on("key2"));
        assert_eq!(c.layout("au05").voice_cancel(), Some("key3"));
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
            c.layout("au05").action("key1", Gesture::Hold),
            &Action::Hold {
                combo: keys::parse_combo("F13").unwrap(),
                listening: true
            }
        );
        assert!(
            matches!(c.layout("au05").action("key2", Gesture::Tap), Action::Keys(k) if k.len() == 2)
        );
        // Untouched defaults survive.
        assert!(c.layout("au05").is_bound("key3", Gesture::Tap));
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
            c.layout("au05").action("key1", Gesture::Hold),
            &Action::Voice {
                deliver: Some(DeliverMode::Orca)
            }
        );
        assert_eq!(
            c.layout("au05").action("key1", Gesture::Double),
            &Action::VoiceToggle {
                deliver: Some(DeliverMode::Type)
            }
        );
        assert!(c.layout("au05").voice_starts_on("key1"));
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
        let Action::Macro(steps) = c.layout("au05").action("key3", Gesture::Double) else {
            panic!("not a macro")
        };
        assert_eq!(steps.len(), 6);
        assert_eq!(steps[1], Step::Text("status?".into()));
        assert_eq!(steps[2], Step::Wait(Duration::from_millis(250)));
        assert_eq!(steps[5], Step::Command("true".into()));
        assert!(
            matches!(c.layout("au05").action("knob", Gesture::Hold), Action::Macro(s) if s.len() == 2)
        );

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
            c.layout("au05").action("key1", Gesture::Hold),
            Action::Hold { .. }
        ));
    }

    fn keys_action(s: &str) -> Action {
        Action::Keys(vec![keys::parse_combo(s).unwrap()])
    }

    #[test]
    fn legacy_au05_tables_mean_the_same_as_before() {
        let c = Config::parse(Some(
            "[bindings.key3]\ntap = \"Ctrl+C\"\n[voice]\ncancel = \"key3\"\n\
             [profiles.browser]\nmatch = [\"firefox\"]\n\
             [profiles.browser.bindings.knob]\nleft = \"Ctrl+Shift+Tab\"\n",
        ))
        .unwrap();
        let au05 = c.layout("au05");
        assert_eq!(au05.action("key3", Gesture::Tap), &keys_action("Ctrl+C"));
        assert_eq!(au05.voice_cancel(), Some("key3"));
        // Untouched defaults survive.
        assert_eq!(au05.action("key2", Gesture::Tap), &Action::VoiceSubmit);
        let p = c.with_profile(c.profile_for(&["firefox"]).unwrap());
        let pl = p.layout("au05");
        assert_eq!(
            pl.action("knob", Gesture::Left),
            &keys_action("Ctrl+Shift+Tab")
        );
        assert_eq!(pl.action("key3", Gesture::Tap), &keys_action("Ctrl+C"));
        assert_eq!(pl.action("knob", Gesture::Right), &keys_action("Down"));
        assert_eq!(
            c.profiles()[0].bindings("au05"),
            vec![("knob", Gesture::Left, &keys_action("Ctrl+Shift+Tab"))]
        );
        // Turning voice cancel off.
        let c = Config::parse(Some("[voice]\ncancel = \"none\"\n")).unwrap();
        assert_eq!(c.layout("au05").voice_cancel(), None);
    }

    #[test]
    fn devices_au05_equals_legacy() {
        let legacy = Config::parse(Some(
            "[bindings.key3]\ntap = \"Ctrl+C\"\n[voice]\ncancel = \"key1\"\n\
             [lights.done]\nknob = \"off\"\n\
             [profiles.browser]\nmatch = [\"firefox\"]\n\
             [profiles.browser.bindings.knob]\nleft = \"Ctrl+Shift+Tab\"\n",
        ))
        .unwrap();
        let new = Config::parse(Some(
            "[devices.au05]\nvoice_cancel = \"key1\"\n\
             [devices.au05.bindings.key3]\ntap = \"Ctrl+C\"\n\
             [devices.au05.lights.done]\nknob = \"off\"\n\
             [profiles.browser]\nmatch = [\"firefox\"]\n\
             [profiles.browser.devices.au05.bindings.knob]\nleft = \"Ctrl+Shift+Tab\"\n",
        ))
        .unwrap();
        assert_eq!(new, legacy);
        assert_eq!(
            Config::effective_toml(Some("[devices.au05.bindings.key3]\ntap = \"Ctrl+C\"\n"))
                .unwrap(),
            Config::effective_toml(Some("[bindings.key3]\ntap = \"Ctrl+C\"\n")).unwrap()
        );
    }

    #[test]
    fn au05_both_ways_is_an_error_naming_both() {
        let err = |s: &str| Config::parse(Some(s)).unwrap_err();
        let e = err("[bindings.key1]\ntap = \"a\"\n[devices.au05.bindings.key2]\ntap = \"b\"\n");
        assert!(
            e.contains("devices.au05.bindings and bindings both set; keep one"),
            "{e}"
        );
        let e = err("[lights.done]\nknob = \"off\"\n[devices.au05.lights.idle]\nknob = \"off\"\n");
        assert!(
            e.contains("devices.au05.lights and lights both set; keep one"),
            "{e}"
        );
        let e = err("[voice]\ncancel = \"key1\"\n[devices.au05]\nvoice_cancel = \"key2\"\n");
        assert!(
            e.contains("devices.au05.voice_cancel and voice.cancel both set; keep one"),
            "{e}"
        );
        let e = err(
            "[profiles.p]\nmatch = [\"a\"]\n[profiles.p.bindings.key1]\ntap = \"a\"\n\
             [profiles.p.devices.au05.bindings.key2]\ntap = \"b\"\n",
        );
        assert!(
            e.contains(
                "profiles.p.devices.au05.bindings and profiles.p.bindings both set; keep one"
            ),
            "{e}"
        );
        assert!(Config::effective_toml(Some(
            "[bindings.key1]\ntap = \"a\"\n[devices.au05.bindings.key2]\ntap = \"b\"\n"
        ))
        .is_err());
    }

    #[test]
    fn siri_defaults_load() {
        let c = Config::builtin();
        let s = c.layout("siri_remote");
        assert_eq!(s.action("back", Gesture::Tap), &keys_action("Escape"));
        assert_eq!(
            s.action("siri", Gesture::Hold),
            &Action::Voice { deliver: None }
        );
        assert_eq!(
            s.action("siri", Gesture::Double),
            &Action::VoiceToggle { deliver: None }
        );
        assert!(!s.is_bound("siri", Gesture::Tap));
        assert!(s.voice_starts_on("siri"));
        assert!(!s.voice_starts_on("select"));
        assert_eq!(s.action("select", Gesture::Tap), &Action::VoiceSubmit);
        assert_eq!(s.action("select", Gesture::Hold), &Action::VoiceSubmit);
        assert_eq!(s.action("up", Gesture::Tap), &keys_action("Up"));
        assert_eq!(s.action("down", Gesture::Tap), &keys_action("Down"));
        assert_eq!(s.action("left", Gesture::Tap), &keys_action("Left"));
        assert_eq!(s.action("right", Gesture::Tap), &keys_action("Right"));
        assert_eq!(s.action("play_pause", Gesture::Tap), &Action::OrcaNext);
        assert_eq!(
            s.action("play_pause", Gesture::Double),
            &Action::VoiceDeliverToggle
        );
        assert_eq!(s.action("tv", Gesture::Tap), &keys_action("Shift+Tab"));
        assert_eq!(
            s.action("volume_up", Gesture::Tap),
            &keys_action("VolumeUp")
        );
        assert_eq!(
            s.action("volume_down", Gesture::Tap),
            &keys_action("VolumeDown")
        );
        assert_eq!(s.action("mute", Gesture::Tap), &keys_action("Mute"));
        assert!(!s.is_bound("power", Gesture::Tap));
        // Back throws a recording away, like the AU05's bottom key.
        assert_eq!(s.voice_cancel(), Some("back"));
        // Every bound control is one of the remote's.
        let kind = agentally_api::devices::find("siri_remote").unwrap();
        for (control, _, _) in s.bindings() {
            assert!(kind.control(control).is_some(), "{control}");
        }
        // An unknown device has nothing bound.
        assert!(c.layout("nope").bindings().is_empty());
        assert_eq!(
            c.layout("nope").action("select", Gesture::Tap),
            &Action::None
        );
    }

    #[test]
    fn picokey_defaults_load() {
        let c = Config::builtin();
        let s = c.layout("picokey");
        assert_eq!(
            s.action("talk", Gesture::Hold),
            &Action::Voice { deliver: None }
        );
        assert_eq!(
            s.action("talk", Gesture::Double),
            &Action::VoiceToggle { deliver: None }
        );
        assert!(!s.is_bound("talk", Gesture::Tap));
        assert!(s.voice_starts_on("talk"));
        assert_eq!(s.action("yes", Gesture::Tap), &Action::VoiceSubmit);
        assert_eq!(s.action("yes", Gesture::Hold), &Action::VoiceSubmit);
        assert_eq!(s.action("no", Gesture::Tap), &keys_action("Escape"));
        // No double on No, so Escape is instant.
        assert!(!s.is_bound("no", Gesture::Double));
        // The knob presses and turns like the AU05's.
        assert_eq!(s.action("knob", Gesture::Tap), &Action::OrcaNext);
        assert_eq!(
            s.action("knob", Gesture::Double),
            &Action::VoiceDeliverToggle
        );
        assert_eq!(s.action("knob", Gesture::Left), &keys_action("Up"));
        assert_eq!(s.action("knob", Gesture::Right), &keys_action("Down"));
        assert_eq!(s.action("knob", Gesture::PressLeft), &keys_action("PageUp"));
        assert_eq!(
            s.action("knob", Gesture::PressRight),
            &keys_action("PageDown")
        );
        // No throws a recording away, like the AU05's bottom key.
        assert_eq!(s.voice_cancel(), Some("no"));
        let kind = agentally_api::devices::find("picokey").unwrap();
        for (control, _, _) in s.bindings() {
            assert!(kind.control(control).is_some(), "{control}");
        }
    }

    #[test]
    fn picokey_lights_is_an_error() {
        let e = Config::parse(Some("[devices.picokey.lights.done]\nknob = \"off\"\n")).unwrap_err();
        assert!(
            e.contains("devices.picokey.lights: the SikaiCase PicoKey has no lights"),
            "{e}"
        );
    }

    #[test]
    fn siri_bindings_do_not_touch_au05() {
        let builtin = Config::builtin();
        let c = Config::parse(Some(
            "[devices.siri_remote.bindings.select]\ntap = \"Ctrl+C\"\n",
        ))
        .unwrap();
        assert_eq!(c.layout("au05"), builtin.layout("au05"));
        assert_eq!(
            c.layout("siri_remote").action("select", Gesture::Tap),
            &keys_action("Ctrl+C")
        );
        // The rest of the remote's defaults stay.
        assert_eq!(
            c.layout("siri_remote").action("select", Gesture::Hold),
            &Action::VoiceSubmit
        );
        let c = Config::parse(Some("[devices.siri_remote]\nvoice_cancel = \"tv\"\n")).unwrap();
        assert_eq!(c.layout("siri_remote").voice_cancel(), Some("tv"));
        assert_eq!(c.layout("au05").voice_cancel(), Some("key3"));
        let c = Config::parse(Some("[devices.siri_remote]\nvoice_cancel = \"none\"\n")).unwrap();
        assert_eq!(c.layout("siri_remote").voice_cancel(), None);
    }

    #[test]
    fn unknown_device_control_and_turn_errors() {
        let err = |s: &str| Config::parse(Some(s)).unwrap_err();
        let e = err("[devices.au06.bindings.key1]\ntap = \"a\"\n");
        assert!(
            e.contains("devices.au06: unknown device (au05, siri_remote, picokey)"),
            "{e}"
        );
        let e = err("[devices.siri_remote.bindings.key1]\ntap = \"a\"\n");
        assert!(
            e.contains(
                "devices.siri_remote.bindings.key1: unknown control (select, up, down, left, \
                 right, back, tv, play_pause, siri, volume_up, volume_down, mute, power)"
            ),
            "{e}"
        );
        let e = err("[devices.siri_remote.bindings.select]\nleft = \"a\"\n");
        assert!(
            e.contains("devices.siri_remote.bindings.select.left: select does not turn"),
            "{e}"
        );
        let e = err("[devices.au05.bindings.key1]\nleft = \"a\"\n");
        assert!(e.contains("only the knob turns"), "{e}");
        let e = err("[devices.au05.bindings.key4]\ntap = \"a\"\n");
        assert!(
            e.contains("bindings.key4: unknown control (key1, key2, key3, knob)"),
            "{e}"
        );
        let e = err("[devices.siri_remote]\nvoice_cancel = \"key3\"\n");
        assert!(e.contains("devices.siri_remote.voice_cancel"), "{e}");
        let e = err("[devices.siri_remote.bindings.select]\ntap = \"voice\"\n");
        assert!(
            e.contains("devices.siri_remote.bindings.select.tap") && e.contains("push-to-talk"),
            "{e}"
        );
        let e = err("[devices.siri_remote]\nbindigns = {}\n");
        assert!(e.contains("bindigns"), "{e}");
        let e = err(
            "[profiles.p]\nmatch = [\"a\"]\n[profiles.p.devices.siri_remote.bindings.knob]\ntap = \"a\"\n",
        );
        assert!(
            e.contains("profiles.p.devices.siri_remote.bindings.knob: unknown control"),
            "{e}"
        );
        let e = err(
            "[profiles.p]\nmatch = [\"a\"]\n[profiles.p.devices.tv.bindings.up]\ntap = \"a\"\n",
        );
        assert!(
            e.contains("profiles.p.devices.tv: unknown device (au05, siri_remote, picokey)"),
            "{e}"
        );
    }

    #[test]
    fn siri_lights_is_an_error() {
        let e =
            Config::parse(Some("[devices.siri_remote.lights.done]\nknob = \"off\"\n")).unwrap_err();
        assert!(
            e.contains("devices.siri_remote.lights: the Apple TV Siri Remote has no lights"),
            "{e}"
        );
    }

    #[test]
    fn profile_device_bindings_overlay_only_that_device() {
        let c = Config::parse(Some(
            "[profiles.browser]\nmatch = [\"firefox\"]\n\
             [profiles.browser.devices.siri_remote.bindings.left]\ntap = \"Ctrl+Shift+Tab\"\n",
        ))
        .unwrap();
        let p = c.profile_for(&["firefox"]).unwrap();
        assert_eq!(
            p.bindings("siri_remote"),
            vec![("left", Gesture::Tap, &keys_action("Ctrl+Shift+Tab"))]
        );
        assert!(p.bindings("au05").is_empty());
        let b = c.with_profile(p);
        assert_eq!(
            b.layout("siri_remote").action("left", Gesture::Tap),
            &keys_action("Ctrl+Shift+Tab")
        );
        // The rest of the remote's layout and the AU05's stay.
        assert_eq!(
            b.layout("siri_remote").action("right", Gesture::Tap),
            &keys_action("Right")
        );
        assert_eq!(b.layout("au05"), c.layout("au05"));
        // The base config is untouched.
        assert_eq!(
            c.layout("siri_remote").action("left", Gesture::Tap),
            &keys_action("Left")
        );
    }

    #[test]
    fn siri_binding_value_replaces_whole() {
        // A table value replaces a table value whole, for devices and profiles.
        let mut base: Table = "[devices.siri_remote.bindings.siri]\nhold = { hold = \"F13\" }\n\
             [profiles.p.devices.siri_remote.bindings.siri]\nhold = { hold = \"F13\" }\n"
            .parse()
            .unwrap();
        let over: Table = "[devices.siri_remote.bindings.siri]\nhold = { command = \"x\" }\n\
             [profiles.p.devices.siri_remote.bindings.siri]\nhold = { command = \"x\" }\n"
            .parse()
            .unwrap();
        merge(&mut base, over, &mut Vec::new());
        let text = toml::to_string(&base).unwrap();
        assert!(!text.contains("F13"), "{text}");
        assert_eq!(text.matches("command = \"x\"").count(), 2, "{text}");
        // And through the real defaults.
        let c = Config::parse(Some(
            "[devices.siri_remote.bindings.siri]\nhold = { command = \"true\" }\n",
        ))
        .unwrap();
        assert_eq!(
            c.layout("siri_remote").action("siri", Gesture::Hold),
            &Action::Command("true".into())
        );
        assert_eq!(
            c.layout("siri_remote").action("siri", Gesture::Double),
            &Action::VoiceToggle { deliver: None }
        );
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
