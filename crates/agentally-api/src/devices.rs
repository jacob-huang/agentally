//! The catalog of devices agentally can drive: each one's controls and
//! capabilities. Pure data; the daemon's drivers and the menus read it.

/// One control (key, knob, button) of a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlSpec {
    /// Name in config tables, events and the CLI: `key1`, `select`.
    pub name: &'static str,
    /// A phrase for people: "the top key", "the knob", "Select".
    pub label: &'static str,
    /// The control turns (reports steps), like a knob.
    pub turns: bool,
}

/// A kind of device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceKind {
    /// Stable id used in config, the state file and the API.
    pub id: &'static str,
    /// The name people see everywhere the device is named.
    pub name: &'static str,
    pub controls: &'static [ControlSpec],
    /// Has lights agentally can drive.
    pub lights: bool,
    /// Reports a battery level.
    pub battery: bool,
    /// Has settings stored on the device.
    pub settings: bool,
}

const fn key(name: &'static str, label: &'static str) -> ControlSpec {
    ControlSpec {
        name,
        label,
        turns: false,
    }
}

/// The Ulanzi Vibekey AU05 keypad.
pub const AU05: DeviceKind = DeviceKind {
    id: "au05",
    name: "Ulanzi Vibekey AU05",
    controls: &[
        key("key1", "the top key"),
        key("key2", "the middle key"),
        key("key3", "the bottom key"),
        ControlSpec {
            name: "knob",
            label: "the knob",
            turns: true,
        },
    ],
    lights: true,
    battery: true,
    settings: true,
};

/// The Apple TV Siri Remote.
pub const SIRI_REMOTE: DeviceKind = DeviceKind {
    id: "siri_remote",
    name: "Apple TV Siri Remote",
    controls: &[
        key("select", "Select"),
        key("up", "Up"),
        key("down", "Down"),
        key("left", "Left"),
        key("right", "Right"),
        key("back", "Back"),
        key("tv", "TV"),
        key("play_pause", "Play/Pause"),
        key("siri", "Siri"),
        key("volume_up", "Volume Up"),
        key("volume_down", "Volume Down"),
        key("mute", "Mute"),
        key("power", "Power"),
    ],
    lights: false,
    battery: true,
    settings: false,
};

/// The SikaiCase PicoKey, by cable or through its 2.4 GHz receiver: three
/// keys and a knob that presses and turns. Its one light shows charging and
/// is not driven.
pub const PICOKEY: DeviceKind = DeviceKind {
    id: "picokey",
    name: "SikaiCase PicoKey",
    controls: &[
        key("talk", "Push-to-talk"),
        key("yes", "Yes"),
        key("no", "No"),
        ControlSpec {
            name: "knob",
            label: "the knob",
            turns: true,
        },
    ],
    lights: false,
    battery: false,
    settings: false,
};

/// Every known device, the AU05 first.
pub const ALL: &[&DeviceKind] = &[&AU05, &SIRI_REMOTE, &PICOKEY];

/// The device with this id (`"auto"` is not a device).
pub fn find(id: &str) -> Option<&'static DeviceKind> {
    ALL.iter().copied().find(|d| d.id == id)
}

impl DeviceKind {
    /// One of this device's controls by name.
    pub fn control(&self, name: &str) -> Option<&'static ControlSpec> {
        self.controls.iter().find(|c| c.name == name)
    }
}

/// The error for an id that is neither `auto` nor a known device, listing
/// the ids that are.
pub fn unknown_device(id: &str) -> String {
    let ids: Vec<&str> = std::iter::once("auto")
        .chain(ALL.iter().map(|d| d.id))
        .collect();
    format!("unknown device {id:?} ({})", ids.join(", "))
}
