//! Local socket protocol between `agentallyd` and its clients, documented
//! for other programs in docs/API.md (the API version is [`API_VERSION`]).
//!
//! Transport: a Unix stream socket, one JSON object per line in each direction.
//! A client sends [`Request`] lines; the daemon answers each with one
//! [`Message`]. After `subscribe` the connection becomes a one-way stream of
//! `Message::Event` lines until the client disconnects.

pub mod agents;
pub mod devices;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The socket API's version (docs/API.md). Within a version, changes only
/// add: new requests, new optional fields, new event kinds. Clients skip
/// what they do not know. Bumped on an incompatible change.
pub const API_VERSION: u32 = 1;

/// Socket path: `$AGENTALLY_SOCKET` (or the older `$VIBEKEY_SOCKET`), else `$XDG_RUNTIME_DIR/agentally/agentallyd.sock`,
/// else `<temp dir>/agentally-<user>/agentallyd.sock`. On macOS the second choice is
/// `~/Library/Application Support/agentally/agentallyd.sock`: the temp dir differs
/// between a login agent and programs that set their own `TMPDIR`.
pub fn socket_path() -> PathBuf {
    if let Some(p) =
        std::env::var_os("AGENTALLY_SOCKET").or_else(|| std::env::var_os("VIBEKEY_SOCKET"))
    {
        return p.into();
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join("Library/Application Support/agentally/agentallyd.sock");
    }
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        return PathBuf::from(dir).join("agentally").join("agentallyd.sock");
    }
    let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
    std::env::temp_dir()
        .join(format!("agentally-{user}"))
        .join("agentallyd.sock")
}

/// Present while agentally is quit (`agentally stop`, "Quit agentally" in a
/// menu): the menus hide instead of showing agentallyd as missing.
/// agentallyd removes it when it starts. Next to the socket, so on Linux it
/// is gone at logout with the rest of the runtime directory.
pub fn quit_marker(socket: &std::path::Path) -> PathBuf {
    socket.with_file_name("quit")
}

/// Agent state, most urgent first: the derived `Ord` is the LED priority
/// (`Listening < Waiting < …`), so the minimum across sessions wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    /// Voice input recording or transcribing. First because the user is
    /// holding the key right now and needs to see that it took; it is
    /// short-lived, and the state underneath shows again when it ends.
    Listening,
    /// An agent needs approval or an answer.
    Waiting,
    /// A turn failed.
    Error,
    /// Tools running or model generating.
    Working,
    /// Turn finished and not yet acknowledged.
    Done,
    /// Nothing active.
    Idle,
}

impl AgentState {
    pub const ALL: [AgentState; 6] = [
        AgentState::Listening,
        AgentState::Waiting,
        AgentState::Error,
        AgentState::Working,
        AgentState::Done,
        AgentState::Idle,
    ];

    pub fn name(self) -> &'static str {
        match self {
            AgentState::Waiting => "waiting",
            AgentState::Error => "error",
            AgentState::Listening => "listening",
            AgentState::Working => "working",
            AgentState::Done => "done",
            AgentState::Idle => "idle",
        }
    }

    pub fn parse(s: &str) -> Option<AgentState> {
        AgentState::ALL.into_iter().find(|a| a.name() == s)
    }
}

/// Client → daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Ping,
    Status,
    Subscribe,
    /// Create or update one agent session (e.g. from a Claude Code hook).
    #[serde(rename = "session.update")]
    SessionUpdate {
        source: String,
        id: String,
        state: AgentState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        /// Hook event that caused the update (diagnostics).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        event: Option<String>,
    },
    /// Forget one session.
    #[serde(rename = "session.end")]
    SessionEnd {
        source: String,
        id: String,
    },
    /// Switch where dictation goes until the daemon restarts: "type",
    /// "orca", "command", or "default" (back to the config).
    #[serde(rename = "voice.deliver")]
    VoiceDeliver {
        mode: String,
    },
    /// Read the on-device key table again.
    #[serde(rename = "keys.refresh")]
    KeysRefresh,
    /// The focused application changed (from the GNOME Shell extension or
    /// `agentally focus`). `app` is its id or window class; `names` are more
    /// names to match profiles against (e.g. both). Empty `app`: none.
    Focus {
        app: String,
        #[serde(default)]
        names: Vec<String>,
    },
    /// A raw agent hook event; the daemon maps it to a session state using
    /// the `[hooks.<agent>]` table of its config.
    Hook {
        agent: String,
        event: String,
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        /// Event subtype, e.g. Claude Code's `notification_type`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        /// The tool the event is about (`tool_name` in the agent's payload),
        /// for the session's reason: "asks to run Bash".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool: Option<String>,
        /// The Orca terminal the agent runs in, if any (for voice delivery).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        orca: Option<OrcaTerminal>,
    },
    /// List sessions.
    Sessions,
    /// Bring the Orca terminal of a listed session to the front (the GNOME
    /// panel menu). Only handles of current sessions are accepted.
    #[serde(rename = "orca.show")]
    OrcaShow {
        handle: String,
    },
    /// One step of `agentally fix-lights`. The daemon answers with
    /// [`Message::Frames`]: what it sent and what came back during the step.
    #[serde(rename = "lights.repair")]
    LightsRepair {
        step: RepairStep,
    },
    /// The settings stored on the keypad, read from it; with `set`, after
    /// making that one change and reading it back. Answered with
    /// [`Message::DeviceSettings`].
    #[serde(rename = "device.settings")]
    DeviceSettings {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        set: Option<DeviceChange>,
    },
    /// Make this device the active one, remembered across restarts.
    /// `"auto"` means automatic: whichever present device was used last.
    #[serde(rename = "device.use")]
    UseDevice {
        device: String,
    },
    /// Make this device the active one without the set-up check, and mark
    /// it set up when its first press arrives. Answers [`Message::Ok`] once
    /// the device is active, not after the press.
    #[serde(rename = "device.setup")]
    SetUpDevice {
        device: String,
    },
    /// Take a set-up device off this computer: unpair it where the daemon
    /// can (BlueZ on Linux), drop it from the set-up devices and, if it was
    /// active, switch to another set-up device or to automatic. Refused for
    /// the AU05 while it is the only set-up device. Answered like
    /// [`Request::UseDevice`].
    #[serde(rename = "device.remove")]
    RemoveDevice {
        device: String,
    },
}

/// One change to the keypad's own settings. Each is a fixed command; a client
/// cannot send frames of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "setting", content = "value", rename_all = "snake_case")]
pub enum DeviceChange {
    /// Microphone noise reduction on or off (Ulanzi Studio's switch).
    NoiseReduction(bool),
    /// Seconds without the host until the key unit goes into standby.
    StandbyDelay(u32),
    /// Seconds until the key unit sleeps (offline until a key press); 0 never.
    SleepDelay(u32),
    /// Lighting mode.
    LightsMode(LightsMode),
    /// Brightness 0 to 20 of every LED, solid and breathing, in every mode.
    Brightness(u8),
}

/// Limits of [`DeviceChange`] values.
pub const BRIGHTNESS_MAX: u8 = 20;
/// Breathing speed per state (`speed` in `[lights.<state>]`): 1 is the
/// slowest (one breath in 4.3 s), 6 the fastest (0.5 s); the keypad's own
/// is 4 (1.3 s). docs/LIGHTS.md has the measurements.
pub const SPEED_MIN: u8 = 1;
pub const SPEED_MAX: u8 = 6;

/// Seconds per breath at speed 1 to 6 (camera, 2026-12-12).
pub const BREATH_SECONDS: [f32; 6] = [4.3, 3.3, 2.3, 1.3, 0.7, 0.5];

/// The `speed` a lighting record's breathing level stands for: level 5 to
/// 0 is speed 1 to 6; `None` for level 6 and up, which do not breathe.
pub fn speed_of_level(level: u8) -> Option<u8> {
    (level < SPEED_MAX).then(|| SPEED_MAX - level)
}
pub const STANDBY_DELAY_RANGE: std::ops::RangeInclusive<u32> = 10..=3600;
pub const SLEEP_DELAY_RANGE: std::ops::RangeInclusive<u32> = 60..=86_400;

impl DeviceChange {
    /// `Err` with the reason if the value is out of range.
    pub fn check(self) -> Result<(), String> {
        let ok = match self {
            DeviceChange::NoiseReduction(_) | DeviceChange::LightsMode(_) => true,
            DeviceChange::StandbyDelay(s) => STANDBY_DELAY_RANGE.contains(&s),
            DeviceChange::SleepDelay(s) => s == 0 || SLEEP_DELAY_RANGE.contains(&s),
            DeviceChange::Brightness(b) => b <= BRIGHTNESS_MAX,
        };
        if ok {
            return Ok(());
        }
        Err(match self {
            DeviceChange::StandbyDelay(_) => format!(
                "standby delay must be {} s to {} s",
                STANDBY_DELAY_RANGE.start(),
                STANDBY_DELAY_RANGE.end()
            ),
            DeviceChange::SleepDelay(_) => format!(
                "sleep delay must be never (0), or {} s to {} s",
                SLEEP_DELAY_RANGE.start(),
                SLEEP_DELAY_RANGE.end()
            ),
            _ => format!("brightness must be 0 to {BRIGHTNESS_MAX}"),
        })
    }
}

/// The firmware's lighting mode. agentallyd shows agent states only in Active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightsMode {
    /// Every LED off.
    Off,
    /// Every LED on, solid (Studio's "Always On"); per-LED effects ignored.
    On,
    /// Each LED shows its own effect (Studio's "Active" or work mode).
    Active,
}

impl LightsMode {
    pub fn from_byte(b: u8) -> Option<LightsMode> {
        match b {
            0 => Some(LightsMode::Off),
            1 => Some(LightsMode::On),
            2 => Some(LightsMode::Active),
            _ => None,
        }
    }

    pub fn byte(self) -> u8 {
        match self {
            LightsMode::Off => 0,
            LightsMode::On => 1,
            LightsMode::Active => 2,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            LightsMode::Off => "off",
            LightsMode::On => "on",
            LightsMode::Active => "active",
        }
    }
}

/// The keypad's settings as read back. `None`: no reply in time.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSettings {
    pub noise_reduction: Option<bool>,
    pub standby_delay: Option<u32>,
    pub sleep_delay: Option<u32>,
    /// Raw mode byte; see [`LightsMode::from_byte`].
    pub lights_mode: Option<u8>,
    /// Brightness of Always On (the record's overall brightness).
    pub brightness: Option<u8>,
    /// Solid brightness of key 1, key 2, key 3 and the knob.
    pub solid_brightness: Option<[u8; 4]>,
    /// Breathing brightness of key 1, key 2, key 3 and the knob.
    pub breathing_brightness: Option<[u8; 4]>,
    /// Breathing level of key 1, key 2, key 3 and the knob.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breathing_level: Option<[u8; 4]>,
}

impl DeviceSettings {
    /// Whether the read-back shows `change` in effect; `None` if the setting
    /// was not read back.
    pub fn shows(&self, change: DeviceChange) -> Option<bool> {
        Some(match change {
            DeviceChange::NoiseReduction(on) => self.noise_reduction? == on,
            DeviceChange::StandbyDelay(s) => self.standby_delay? == s,
            DeviceChange::SleepDelay(s) => self.sleep_delay? == s,
            DeviceChange::LightsMode(m) => self.lights_mode? == m.byte(),
            DeviceChange::Brightness(b) => {
                self.brightness? == b
                    && self.solid_brightness? == [b; 4]
                    && self.breathing_brightness? == [b; 4]
            }
        })
    }
}

/// The fixed steps of `agentally fix-lights`, for a key unit whose lights stay
/// dark while it acknowledges every lighting write. A client can only name a
/// step; it cannot send frames of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairStep {
    /// Read-only queries: presence, versions, battery, lighting record,
    /// standby and sleep settings. Changes nothing.
    Snapshot,
    /// Write the effect of every lit LED again.
    Rewrite,
    /// Lighting mode to Off and back, then the effects again.
    ModeCycle,
    /// Host-online off and on, then the effects again.
    OnlineCycle,
    /// The restart command `01 01 0c 00` (vibekey-elements). Acknowledged by
    /// firmware 4.6.3 without any visible restart (2026-12-11).
    Reboot,
}

impl RepairStep {
    pub const ALL: [RepairStep; 5] = [
        RepairStep::Snapshot,
        RepairStep::Rewrite,
        RepairStep::ModeCycle,
        RepairStep::OnlineCycle,
        RepairStep::Reboot,
    ];

    pub fn name(self) -> &'static str {
        match self {
            RepairStep::Snapshot => "snapshot",
            RepairStep::Rewrite => "rewrite",
            RepairStep::ModeCycle => "mode_cycle",
            RepairStep::OnlineCycle => "online_cycle",
            RepairStep::Reboot => "reboot",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    /// Short number for people (1, 2, 3…): the lowest free one when the
    /// session appeared, kept until it ends. 0 for agentally's own sessions
    /// (voice input).
    #[serde(default)]
    pub n: u32,
    /// `n` as one character, shown inside the agent's mark in the top bar:
    /// [`session_mark`]. Empty for agentally's own sessions.
    #[serde(default)]
    pub mark: String,
    /// What kind of agent: claude, codex, pi…; for agents seen only through
    /// Orca, the kind Orca reports. Picks the shape in the top bar.
    #[serde(default)]
    pub agent: String,
    pub source: String,
    pub id: String,
    pub state: AgentState,
    pub cwd: Option<String>,
    /// Orca terminal handle, if the agent runs in one.
    #[serde(default)]
    pub orca: Option<String>,
    /// The process that reported the session (a hook, pi's extension) and
    /// the ones above it, nearest first: the agent's window belongs to one
    /// of them. Empty for sessions seen only through Orca.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pids: Vec<u32>,
    /// The terminal it runs in, e.g. `/dev/pts/3` or `/dev/ttys003`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tty: Option<String>,
    /// Milliseconds since the last update.
    pub updated_ms_ago: u64,
    /// Why it is in its state, in words: "asks to run Bash", "finished its
    /// turn", "went quiet while working". `None` from agentallyd before
    /// 0.3.18 and for agentally's own sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What set the state: the hook event (with its subtype after `:`), or
    /// `orca:<state>` for a session seen only through Orca, or `timeout`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
}

/// Something wrong that a person can have fixed: "Fix with …" in the menus,
/// `agentally fix`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    /// For programs: `config`, `key_actions`, `input_grab` or `hooks`
    /// (more may come; treat an unknown kind like any other).
    pub kind: String,
    /// One line for people.
    pub text: String,
}

/// How long ago, in words: "just now", "3 min ago", "2 h ago", "4 days ago".
/// Coarse on purpose: menus refresh every half minute.
pub fn ago(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=172_799 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86_400),
    }
}

/// A session number as one character: 1–9, then A–Z (10–35), then a–z
/// (36–61); `*` past that. `None` for 0 (agentally's own sessions).
pub fn session_mark(n: u32) -> Option<char> {
    let c = match n {
        0 => return None,
        1..=9 => b'0' + n as u8,
        10..=35 => b'A' + (n - 10) as u8,
        36..=61 => b'a' + (n - 36) as u8,
        _ => b'*',
    };
    Some(c as char)
}

/// An Orca-managed terminal, as seen from inside it
/// (`ORCA_TERMINAL_HANDLE`, `ORCA_CLI_COMMAND`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrcaTerminal {
    pub handle: String,
    /// Path of the `orca` CLI; it is often not on the daemon's PATH.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli: Option<String>,
}

/// Key-unit firmware versions whose lighting record layout has been checked on
/// hardware. agentallyd writes the LEDs only on these unless told otherwise.
pub const TESTED_FIRMWARE: &[&str] = &["4.6.3"];

/// Daemon → client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // a few messages a second at most
pub enum Message {
    Pong {
        /// The same as `api`; kept for clients written before `api`.
        protocol: u32,
        /// [`API_VERSION`]; 0 from agentallyd before 0.3.16.
        #[serde(default)]
        api: u32,
        daemon: String,
    },
    Status {
        status: Status,
    },
    Subscribed {
        /// [`API_VERSION`]; 0 from agentallyd before 0.3.16.
        #[serde(default)]
        api: u32,
    },
    /// Request accepted (session updates).
    Ok,
    Sessions {
        sessions: Vec<SessionInfo>,
    },
    /// `t_ms`: Unix time in milliseconds when the daemon saw the event.
    Event {
        t_ms: u64,
        event: Event,
    },
    /// Frames of a repair step: `> hex` sent, `< hex` received, each after
    /// `+<ms>` since the step began. Heartbeats and their echoes are left out.
    Frames {
        frames: Vec<String>,
    },
    /// Reply to `device.settings`. `changed`: a write was sent (false when
    /// the keypad already had the value, or nothing was asked to change).
    DeviceSettings {
        settings: DeviceSettings,
        changed: bool,
    },
    Error {
        message: String,
    },
}

/// A physical control that has press and release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    /// Top key (voice key on the factory layout).
    Key1,
    /// Middle key.
    Key2,
    /// Bottom key.
    Key3,
    /// Knob press.
    Knob,
}

impl Button {
    pub const ALL: [Button; 4] = [Button::Key1, Button::Key2, Button::Key3, Button::Knob];

    pub fn name(self) -> &'static str {
        match self {
            Button::Key1 => "key1",
            Button::Key2 => "key2",
            Button::Key3 => "key3",
            Button::Knob => "knob",
        }
    }

    pub fn parse(s: &str) -> Option<Button> {
        Button::ALL.into_iter().find(|b| b.name() == s)
    }
}

/// A recognised gesture on one control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gesture {
    /// Press and release, shorter than the hold time.
    Tap,
    /// Two taps within the double-tap window.
    Double,
    /// Held past the hold time (fires while still held).
    Hold,
    /// Released after a hold.
    Release,
    /// Knob turned counter-clockwise one step.
    Left,
    /// Knob turned clockwise one step.
    Right,
    /// Knob turned counter-clockwise while pressed.
    PressLeft,
    /// Knob turned clockwise while pressed.
    PressRight,
}

impl Gesture {
    pub const ALL: [Gesture; 8] = [
        Gesture::Tap,
        Gesture::Double,
        Gesture::Hold,
        Gesture::Release,
        Gesture::Left,
        Gesture::Right,
        Gesture::PressLeft,
        Gesture::PressRight,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Gesture::Tap => "tap",
            Gesture::Double => "double",
            Gesture::Hold => "hold",
            Gesture::Release => "release",
            Gesture::Left => "left",
            Gesture::Right => "right",
            Gesture::PressLeft => "press_left",
            Gesture::PressRight => "press_right",
        }
    }

    pub fn parse(s: &str) -> Option<Gesture> {
        Gesture::ALL.into_iter().find(|g| g.name() == s)
    }

    /// Knob-only gestures.
    pub fn is_rotation(self) -> bool {
        matches!(
            self,
            Gesture::Left | Gesture::Right | Gesture::PressLeft | Gesture::PressRight
        )
    }
}

/// Who is handling the controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Heartbeat running: controls arrive as vendor events, nothing is typed.
    Vendor,
    /// Control handed back (idle or daemon stopping): the firmware types its
    /// stored key table.
    Native,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Battery {
    pub millivolts: u16,
    pub percent: Option<u8>,
    pub charging: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// Key or knob press / release.
    Button { button: Button, pressed: bool },
    /// Knob rotation: +1 per step clockwise, -1 counter-clockwise.
    Knob { delta: i32 },
    /// Battery level or charging state changed.
    Battery { battery: Battery },
    /// The most urgent state across all sessions changed.
    Agent { state: AgentState },
    /// A gesture was recognised (whether or not an action is bound to it).
    Gesture { control: Button, gesture: Gesture },
    /// Dictation delivery switched (runtime): "type", "orca" or "command".
    VoiceDeliver { mode: String },
    /// The bindings profile changed with the focused application; `None`
    /// means the base bindings.
    Profile {
        name: Option<String>,
        app: Option<String>,
    },
    /// Voice input progress: recording, transcribing, delivered (with the
    /// text), empty, cancelled or error (with the reason).
    Voice {
        state: VoiceState,
        detail: Option<String>,
    },
    /// A session appeared, ended, or changed state, kind, folder or
    /// terminal: read `sessions` again. `count`: how many there are now.
    Sessions { count: usize },
    /// Connection, key-unit presence or mode changed (another device than
    /// the AU05: its connection).
    Device {
        connected: bool,
        key_unit_online: Option<bool>,
        mode: Option<Mode>,
    },
    /// The config file was read again (it changed): `error` is why it was
    /// not applied (the previous config stays in effect), `None` if it was.
    Config { error: Option<String> },
    /// A control of the active device was pressed or released (sent for
    /// every device; for the AU05 `Button` is sent as well).
    Control {
        device: String,
        control: String,
        pressed: bool,
    },
    /// A turning control moved: +1 per step clockwise, -1 counter-clockwise.
    ControlTurn {
        device: String,
        control: String,
        delta: i32,
    },
    /// A gesture on a control of any device.
    ControlGesture {
        device: String,
        control: String,
        gesture: Gesture,
    },
    /// The active device, or how it was chosen, changed (also after every
    /// `device.use`), or the active device was set up; `None` means none.
    /// Read `status` again.
    ActiveDevice { device: Option<String> },
}

/// The active device as the menus need to know it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    /// Catalog id: `au05`, `siri_remote`.
    pub id: String,
    pub name: String,
    /// Names of its controls.
    pub controls: Vec<String>,
    pub lights: bool,
    pub battery: bool,
    pub settings: bool,
    /// It was chosen automatically, not by the user.
    pub automatic: bool,
}

/// A device the daemon knows about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownDevice {
    pub id: String,
    pub name: String,
    /// It has been set up (paired or used) before.
    pub set_up: bool,
    /// It is plugged in or in range now.
    pub present: bool,
    pub active: bool,
    /// This daemon has a driver for it; without one it cannot be used.
    #[serde(default)]
    pub supported: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    /// [`API_VERSION`]; 0 from agentallyd before 0.3.16.
    #[serde(default)]
    pub api: u32,
    pub daemon: String,
    /// The active device is there: the AU05's receiver (USB dongle) is
    /// present and open; the Siri Remote is followed (Linux: a paired remote,
    /// whether or not its link is up; macOS: connected within the last 30 s).
    pub connected: bool,
    pub serial: Option<String>,
    /// Why the receiver is left alone although it is plugged in (macOS:
    /// Ulanzi Studio is running).
    #[serde(default)]
    pub conflict: Option<String>,
    /// Why the active device gives no input although it may look connected
    /// (macOS: Input Monitoring is off); filled by its driver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_error: Option<String>,
    pub receiver_firmware: Option<String>,
    pub key_unit_firmware: Option<String>,
    /// Key unit reachable over the radio link (receiver's status byte).
    pub key_unit_online: Option<bool>,
    pub mode: Option<Mode>,
    pub battery: Option<Battery>,
    pub heartbeats_sent: u64,
    /// Milliseconds since the receiver last echoed a heartbeat.
    pub last_echo_ms_ago: Option<u64>,
    /// Milliseconds since the last button or knob event.
    pub last_input_ms_ago: Option<u64>,
    pub subscribers: usize,
    /// Most urgent state across sessions.
    pub agent_state: Option<AgentState>,
    pub sessions: usize,
    /// Light effect per LED as last written or read: 0 off, 1 solid, 2 breathing
    /// (key 1, key 2, key 3, knob).
    pub lights: Option<[u8; 4]>,
    /// Global lighting mode: 0 always off, 1 always on, 2 active (work).
    pub lighting_mode: Option<u8>,
    /// Config file in use, if any.
    pub config_path: Option<String>,
    /// Last config load error; the previous good config stays in effect.
    pub config_error: Option<String>,
    /// Key actions need /dev/uinput; set when it cannot be opened.
    pub injection_error: Option<String>,
    /// Last voice input failure (capture or speech-to-text), cleared by the
    /// next success.
    #[serde(default)]
    pub voice_error: Option<String>,
    /// Where dictation goes for voice bindings without their own `deliver`.
    #[serde(default)]
    pub voice_deliver: Option<String>,
    /// `voice_deliver` comes from a runtime switch, not the config.
    #[serde(default)]
    pub voice_deliver_switched: bool,
    /// Focused application as last reported, if any.
    #[serde(default)]
    pub focus_app: Option<String>,
    /// Bindings profile in effect for it; `None` = base bindings.
    #[serde(default)]
    pub profile: Option<String>,
    /// The on-device key table (what the firmware types when agentallyd is
    /// not driving the keys); empty until read.
    #[serde(default)]
    pub key_table: Vec<KeySlot>,
    #[serde(default)]
    pub key_table_age_ms: Option<u64>,
    /// Interface 2's input devices are held exclusively, so a wake press
    /// after an idle handoff does not reach the desktop.
    #[serde(default)]
    pub input_grabbed: bool,
    #[serde(default)]
    pub input_grab_error: Option<String>,
    /// A newer release of agentally, if the last check found one.
    #[serde(default)]
    pub update: Option<String>,
    /// What is wrong now, for the menus; empty from agentallyd before 0.3.18.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<Problem>,
    /// The active device; `None` from an older daemon or when there is none.
    #[serde(default)]
    pub device: Option<DeviceInfo>,
    /// Every device the daemon knows about.
    #[serde(default)]
    pub devices: Vec<KnownDevice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeySlot {
    /// `key1` … `key3`, `knob`, `knob_right`, `knob_left`.
    pub control: String,
    /// The binding as a shortcut, e.g. `Super+E`.
    pub binding: String,
    /// Its native report names this control alone, so a wake press on it
    /// counts as a gesture.
    pub wake: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceState {
    Recording,
    Transcribing,
    Delivered,
    /// Nothing heard, or the recording was too short.
    Empty,
    Cancelled,
    Error,
}

impl VoiceState {
    pub fn name(self) -> &'static str {
        match self {
            VoiceState::Recording => "recording",
            VoiceState::Transcribing => "transcribing",
            VoiceState::Delivered => "delivered",
            VoiceState::Empty => "empty",
            VoiceState::Cancelled => "cancelled",
            VoiceState::Error => "error",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn au05_controls_are_the_four_buttons() {
        let names: Vec<_> = devices::AU05.controls.iter().map(|c| c.name).collect();
        assert_eq!(names, ["key1", "key2", "key3", "knob"]);
        let turning: Vec<_> = devices::AU05
            .controls
            .iter()
            .filter(|c| c.turns)
            .map(|c| c.name)
            .collect();
        assert_eq!(turning, ["knob"]);
    }

    #[test]
    fn every_au05_control_parses_as_a_button() {
        for c in devices::AU05.controls {
            assert!(Button::parse(c.name).is_some(), "{}", c.name);
        }
    }

    #[test]
    fn siri_remote_has_no_lights_and_no_turning_control() {
        let d = &devices::SIRI_REMOTE;
        assert!(!d.lights);
        assert!(d.controls.iter().all(|c| !c.turns));
        assert!(d.control("select").is_some());
        assert!(d.control("key1").is_none());
    }

    #[test]
    fn find_knows_both_ids_and_nothing_else() {
        assert_eq!(devices::find("au05").unwrap().id, "au05");
        assert_eq!(devices::find("siri_remote").unwrap().id, "siri_remote");
        assert!(devices::find("auto").is_none());
    }

    #[test]
    fn status_without_device_fields_parses() {
        let s: Status = serde_json::from_str(
            r#"{"daemon":"0.3.20","connected":true,"serial":null,"receiver_firmware":null,"key_unit_firmware":null,"key_unit_online":null,"mode":null,"battery":null,"heartbeats_sent":0,"last_echo_ms_ago":null,"last_input_ms_ago":null,"subscribers":0,"agent_state":null,"sessions":0,"lights":null,"lighting_mode":null,"config_path":null,"config_error":null,"injection_error":null}"#,
        )
        .unwrap();
        assert_eq!(s.device, None);
        assert!(s.devices.is_empty());
    }

    #[test]
    fn unknown_device_lists_auto_then_the_catalog() {
        assert_eq!(
            devices::unknown_device("sirri"),
            r#"unknown device "sirri" (auto, au05, siri_remote, picokey)"#
        );
    }

    /// Clients match on these `kind` strings; they must not change.
    #[test]
    fn device_event_kinds_are_stable() {
        let kind = |e: Event| {
            serde_json::to_value(e).unwrap()["kind"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let (device, control) = (String::from("siri_remote"), String::from("select"));
        assert_eq!(
            kind(Event::Control {
                device: device.clone(),
                control: control.clone(),
                pressed: true
            }),
            "control"
        );
        assert_eq!(
            kind(Event::ControlTurn {
                device: device.clone(),
                control: control.clone(),
                delta: 1
            }),
            "control_turn"
        );
        assert_eq!(
            kind(Event::ControlGesture {
                device,
                control,
                gesture: Gesture::Tap
            }),
            "control_gesture"
        );
        assert_eq!(
            serde_json::to_string(&Event::ActiveDevice {
                device: Some("au05".into())
            })
            .unwrap(),
            r#"{"kind":"active_device","device":"au05"}"#
        );
        assert_eq!(
            serde_json::to_string(&Event::ActiveDevice { device: None }).unwrap(),
            r#"{"kind":"active_device","device":null}"#
        );
    }

    #[test]
    fn use_device_round_trips() {
        let r = Request::UseDevice {
            device: "auto".into(),
        };
        let j = serde_json::to_string(&r).unwrap();
        assert_eq!(j, r#"{"cmd":"device.use","device":"auto"}"#);
        assert_eq!(serde_json::from_str::<Request>(&j).unwrap(), r);
    }

    #[test]
    fn device_setup_request_round_trips() {
        let r = Request::SetUpDevice {
            device: "siri_remote".into(),
        };
        let j = serde_json::to_string(&r).unwrap();
        assert_eq!(j, r#"{"cmd":"device.setup","device":"siri_remote"}"#);
        assert_eq!(serde_json::from_str::<Request>(&j).unwrap(), r);
    }

    #[test]
    fn remove_device_request_json() {
        let r = Request::RemoveDevice {
            device: "siri_remote".into(),
        };
        let j = serde_json::to_string(&r).unwrap();
        assert_eq!(j, r#"{"cmd":"device.remove","device":"siri_remote"}"#);
        assert_eq!(serde_json::from_str::<Request>(&j).unwrap(), r);
    }

    #[test]
    fn known_device_without_supported_reads_false() {
        let k: KnownDevice = serde_json::from_str(
            r#"{"id":"au05","name":"AU05","set_up":true,"present":true,"active":true}"#,
        )
        .unwrap();
        assert!(!k.supported);
    }

    #[test]
    fn status_without_device_error_reads_none() {
        // An older daemon's status has no such key; None is not written.
        let j = serde_json::to_string(&Status::default()).unwrap();
        assert!(!j.contains("device_error"));
        let s: Status = serde_json::from_str(&j).unwrap();
        assert_eq!(s.device_error, None);
        let with = Status {
            device_error: Some("x".into()),
            ..Status::default()
        };
        let j = serde_json::to_string(&with).unwrap();
        assert!(j.contains(r#""device_error":"x""#));
        assert_eq!(serde_json::from_str::<Status>(&j).unwrap(), with);
    }

    #[test]
    fn session_marks_are_one_character() {
        let m = |n| session_mark(n).map(String::from).unwrap_or_default();
        let all: String = (1..=61).map(m).collect();
        assert_eq!(
            all,
            "123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
        );
        assert_eq!(m(0), "");
        assert_eq!(m(62), "*");
    }

    #[test]
    fn focus_request_from_the_gnome_extension_parses() {
        let r: Request = serde_json::from_str(r#"{"cmd":"focus","app":"firefox","names":["org.mozilla.firefox.desktop","Navigator"]}"#).unwrap();
        assert_eq!(
            r,
            Request::Focus {
                app: "firefox".into(),
                names: vec!["org.mozilla.firefox.desktop".into(), "Navigator".into()]
            }
        );
        let r: Request = serde_json::from_str(r#"{"cmd":"focus","app":""}"#).unwrap();
        assert_eq!(
            r,
            Request::Focus {
                app: String::new(),
                names: vec![]
            }
        );
    }

    #[test]
    fn ago_in_words() {
        assert_eq!(ago(59_999), "just now");
        assert_eq!(ago(60_000), "1 min ago");
        assert_eq!(ago(3_599_999), "59 min ago");
        assert_eq!(ago(3_600_000), "1 h ago");
        assert_eq!(ago(47 * 3_600_000), "47 h ago");
        assert_eq!(ago(48 * 3_600_000), "2 days ago");
    }

    /// The API version in replies, and both directions of version skew: a
    /// client from before `api` reads the new replies, and a new client
    /// reads an old daemon's (api 0).
    #[test]
    fn api_version_is_additive() {
        assert_eq!(
            serde_json::to_string(&Message::Subscribed { api: API_VERSION }).unwrap(),
            r#"{"type":"subscribed","api":1}"#
        );
        assert_eq!(
            serde_json::to_string(&Message::Pong {
                protocol: API_VERSION,
                api: API_VERSION,
                daemon: "0.3.16".into()
            })
            .unwrap(),
            r#"{"type":"pong","protocol":1,"api":1,"daemon":"0.3.16"}"#
        );

        // The message type of 0.3.15, before `api`.
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum Old {
            Pong { protocol: u32, daemon: String },
            Subscribed,
        }
        let old: Old = serde_json::from_str(r#"{"type":"subscribed","api":1}"#).unwrap();
        assert_eq!(old, Old::Subscribed);
        let old: Old =
            serde_json::from_str(r#"{"type":"pong","protocol":1,"api":1,"daemon":"x"}"#).unwrap();
        assert_eq!(
            old,
            Old::Pong {
                protocol: 1,
                daemon: "x".into()
            }
        );

        let new: Message = serde_json::from_str(r#"{"type":"subscribed"}"#).unwrap();
        assert_eq!(new, Message::Subscribed { api: 0 });
        let st: Status = serde_json::from_str(
            &serde_json::to_string(&Status::default())
                .unwrap()
                .replace(r#""api":0,"#, ""),
        )
        .unwrap();
        assert_eq!(st.api, 0);
    }

    #[test]
    fn listening_outranks_waiting() {
        // Dictation usually starts while an agent waits for input.
        assert!(AgentState::Listening < AgentState::Waiting);
        assert_eq!(AgentState::ALL.iter().min(), Some(&AgentState::Listening));
        let mut sorted = AgentState::ALL;
        sorted.sort();
        assert_eq!(sorted, AgentState::ALL);
    }

    #[test]
    fn line_format_is_stable() {
        let r: Request = serde_json::from_str(r#"{"cmd":"subscribe"}"#).unwrap();
        assert_eq!(r, Request::Subscribe);
        let m = Message::Event {
            t_ms: 1,
            event: Event::Button {
                button: Button::Key1,
                pressed: true,
            },
        };
        assert_eq!(
            serde_json::to_string(&m).unwrap(),
            r#"{"type":"event","t_ms":1,"event":{"kind":"button","button":"key1","pressed":true}}"#
        );
        let u: Request = serde_json::from_str(
            r#"{"cmd":"session.update","source":"claude","id":"s1","state":"waiting"}"#,
        )
        .unwrap();
        assert_eq!(
            u,
            Request::SessionUpdate {
                source: "claude".into(),
                id: "s1".into(),
                state: AgentState::Waiting,
                cwd: None,
                event: None
            }
        );
        assert!(AgentState::Waiting < AgentState::Idle);
        assert_eq!(AgentState::parse("done"), Some(AgentState::Done));
        let k = Event::Knob { delta: -1 };
        assert_eq!(
            serde_json::to_string(&k).unwrap(),
            r#"{"kind":"knob","delta":-1}"#
        );
    }
}
