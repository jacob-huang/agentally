//! `agentally device`: show and change the settings stored on the keypad.

use std::io::IsTerminal;
use std::path::PathBuf;
use std::time::Duration;

use agentally_api::{devices, DeviceChange, DeviceSettings, LightsMode, Message, Request, Status};
use clap::ValueEnum;

use crate::{connect, read_msg};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Setting {
    /// Microphone noise reduction: on or off.
    NoiseReduction,
    /// Standby after this long without the host: e.g. 300, 5m (10 s to 1 h).
    Standby,
    /// Sleep (offline until a key press) after: e.g. 1h, or never.
    Sleep,
    /// Lighting mode: active (agent states), on (all solid) or off.
    Lights,
    /// LED brightness 0 to 20, every LED, solid and breathing.
    Brightness,
}

/// One line per known device. An older daemon lists none: then the AU05 is
/// the only device.
pub fn device_list_lines(s: &Status) -> Vec<String> {
    let line = |name: &str, set_up: bool, present: bool, active: Option<bool>| {
        format!(
            "{name}: {}, {}{}",
            if set_up { "set up" } else { "not set up" },
            if present {
                "connected"
            } else {
                "not connected"
            },
            match active {
                Some(true) => "  ← active (automatic)",
                Some(false) => "  ← active (chosen)",
                None => "",
            }
        )
    };
    if s.devices.is_empty() {
        return vec![line(devices::AU05.name, true, s.connected, Some(true))];
    }
    let automatic = s.device.as_ref().is_none_or(|d| d.automatic);
    s.devices
        .iter()
        .map(|d| line(&d.name, d.set_up, d.present, d.active.then_some(automatic)))
        .collect()
}

pub fn list(path: &PathBuf, json: bool) -> Result<(), String> {
    match crate::simple(path, &Request::Status)? {
        Message::Status { status } if json => {
            let list: Vec<_> = status.devices.iter().collect();
            println!(
                "{}",
                serde_json::to_string(&list).map_err(|e| e.to_string())?
            );
        }
        Message::Status { status } => {
            for l in device_list_lines(&status) {
                println!("{l}");
            }
        }
        other => return Err(format!("unexpected reply {other:?}")),
    }
    Ok(())
}

/// The device's name for people; the id if it is not in the catalog.
fn device_name(id: &str) -> String {
    devices::find(id).map_or_else(|| id.to_string(), |d| d.name.to_string())
}

/// The device is one this agentallyd can drive but that is not set up.
fn needs_setup(path: &PathBuf, id: &str) -> bool {
    matches!(
        crate::simple(path, &Request::Status),
        Ok(Message::Status { status })
            if status.devices.iter().any(|k| k.id == id && k.supported && !k.set_up)
    )
}

/// `device use <id|auto>`; one not set up yet is set up first when typed
/// in a terminal.
pub fn use_device(path: &PathBuf, id: &str) -> Result<(), String> {
    let id = id.trim().to_ascii_lowercase();
    if id != "auto" && devices::find(&id).is_none() {
        return Err(devices::unknown_device(&id));
    }
    match crate::simple(path, &Request::UseDevice { device: id.clone() })? {
        Message::Ok if id == "auto" => println!("device: automatic"),
        Message::Ok => println!("device: {} (chosen)", device_name(&id)),
        Message::Error { .. } if std::io::stdin().is_terminal() && needs_setup(path, &id) => {
            println!("The {} is not set up yet; setting it up.", device_name(&id));
            return crate::setup_device::run(path, &id, false);
        }
        Message::Error { message } => return Err(message),
        other => {
            return Err(format!(
                "unexpected reply {other:?} (is agentallyd older than this agentally?)"
            ))
        }
    }
    Ok(())
}

pub fn run(path: &PathBuf, set: Option<(Setting, String)>, json: bool) -> Result<(), String> {
    let change = set.map(|(s, v)| parse(s, &v)).transpose()?;
    // Only the AU05 stores settings; an older daemon has only the AU05.
    if let Ok(Message::Status { status }) = crate::simple(path, &Request::Status) {
        if let Some(d) = status.device.filter(|d| !d.settings) {
            return Err(format!("The {} has no settings stored on it.", d.name));
        }
    }
    let (sock, mut r) = connect(path, &Request::DeviceSettings { set: change })?;
    sock.set_read_timeout(Some(Duration::from_secs(45))).ok();
    match read_msg(&mut r)? {
        (line, Message::DeviceSettings { .. }) if json => println!("{line}"),
        (_, Message::DeviceSettings { settings, changed }) => {
            print(&settings);
            match change {
                Some(c) if changed => println!("\nchanged: {}", describe(c)),
                Some(c) => println!("\nunchanged: the keypad already had {}", describe(c)),
                None => {}
            }
            if let Some(LightsMode::On | LightsMode::Off) =
                settings.lights_mode.and_then(LightsMode::from_byte)
            {
                println!("(agent states show only while the lights are active: agentally device set lights active)");
            }
        }
        (_, Message::Error { message }) => return Err(message),
        (_, other) => {
            return Err(format!(
                "unexpected reply {other:?} (is agentallyd older than this agentally?)"
            ))
        }
    }
    Ok(())
}

fn parse(s: Setting, v: &str) -> Result<DeviceChange, String> {
    let v = v.trim().to_ascii_lowercase();
    let c = match s {
        Setting::NoiseReduction => DeviceChange::NoiseReduction(match v.as_str() {
            "on" | "true" | "1" => true,
            "off" | "false" | "0" => false,
            _ => return Err(format!("noise-reduction: on or off, not {v:?}")),
        }),
        Setting::Standby => DeviceChange::StandbyDelay(seconds(&v)?),
        Setting::Sleep => DeviceChange::SleepDelay(match v.as_str() {
            "never" | "off" => 0,
            _ => seconds(&v)?,
        }),
        Setting::Lights => DeviceChange::LightsMode(match v.as_str() {
            "active" | "work" => LightsMode::Active,
            "on" => LightsMode::On,
            "off" => LightsMode::Off,
            _ => return Err(format!("lights: active, on or off, not {v:?}")),
        }),
        Setting::Brightness => DeviceChange::Brightness(
            v.parse()
                .map_err(|_| format!("brightness: a number 0 to 20, not {v:?}"))?,
        ),
    };
    c.check()?;
    Ok(c)
}

/// `300`, `300s`, `5m`, `2h`.
fn seconds(v: &str) -> Result<u32, String> {
    let (n, unit) = match v.find(|c: char| !c.is_ascii_digit()) {
        Some(i) => v.split_at(i),
        None => (v, "s"),
    };
    let mult = match unit {
        "s" => 1,
        "m" | "min" => 60,
        "h" => 3600,
        _ => return Err(format!("{v:?}: a duration such as 300, 5m or 2h")),
    };
    n.parse::<u32>()
        .ok()
        .and_then(|n| n.checked_mul(mult))
        .ok_or_else(|| format!("{v:?}: a duration such as 300, 5m or 2h"))
}

fn duration(s: u32) -> String {
    match s {
        0 => "never".into(),
        s if s % 3600 == 0 => format!("{} h", s / 3600),
        s if s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

fn describe(c: DeviceChange) -> String {
    match c {
        DeviceChange::NoiseReduction(on) => {
            format!("noise reduction {}", if on { "on" } else { "off" })
        }
        DeviceChange::StandbyDelay(s) => format!("standby after {}", duration(s)),
        DeviceChange::SleepDelay(0) => "sleep never".into(),
        DeviceChange::SleepDelay(s) => format!("sleep after {}", duration(s)),
        DeviceChange::LightsMode(m) => format!("lights {}", m.name()),
        DeviceChange::Brightness(b) => format!("brightness {b}"),
    }
}

fn print(s: &DeviceSettings) {
    let unknown = || "no reply".to_string();
    let row = |label: &str, v: String| println!("{label:<18}{v}");
    row(
        "noise reduction",
        s.noise_reduction
            .map_or_else(unknown, |on| if on { "on" } else { "off" }.into()),
    );
    row(
        "standby after",
        s.standby_delay.map_or_else(unknown, duration),
    );
    row("sleep after", s.sleep_delay.map_or_else(unknown, duration));
    row(
        "lights",
        s.lights_mode
            .map_or_else(unknown, |m| match LightsMode::from_byte(m) {
                Some(LightsMode::Active) => "active (agent states shown)".into(),
                Some(m) => m.name().into(),
                None => format!("unknown mode {m}"),
            }),
    );
    let same = |a: [u8; 4]| a.iter().all(|x| *x == a[0]).then_some(a[0]);
    row(
        "brightness",
        match (s.brightness, s.solid_brightness, s.breathing_brightness) {
            (Some(b), Some(so), Some(br)) if same(so) == Some(b) && same(br) == Some(b) => {
                format!("{b} of 20")
            }
            (Some(b), Some(so), Some(br)) => format!(
                "{b} of 20 when all on; per LED (key 1, 2, 3, knob) solid {so:?}, breathing {br:?}"
            ),
            _ => unknown(),
        },
    );
    row(
        "breathing speed",
        s.breathing_level.map_or_else(unknown, breathing),
    );
}

/// One LED's breathing level as a speed.
fn speed_text(level: u8) -> String {
    match agentally_api::speed_of_level(level) {
        Some(v) => format!(
            "{v} of {}, {} s per breath",
            agentally_api::SPEED_MAX,
            agentally_api::BREATH_SECONDS[usize::from(v - 1)]
        ),
        None => format!("no breathing (level {level})"),
    }
}

/// Breathing levels of key 1, 2, 3 and the knob. Key 1 does not show in
/// Active mode and holds the keypad's own speed while agentally sets the
/// others for the current state.
fn breathing(l: [u8; 4]) -> String {
    let [own, rest @ ..] = l;
    if rest.iter().all(|x| *x == own) {
        speed_text(own)
    } else if rest.iter().all(|x| *x == rest[0]) {
        format!(
            "{} now; the keypad's own {}",
            speed_text(rest[0]),
            speed_text(own)
        )
    } else {
        let speeds: Vec<String> = l
            .iter()
            .map(|x| agentally_api::speed_of_level(*x).map_or("none".into(), |v| v.to_string()))
            .collect();
        format!("per LED (key 1, 2, 3, knob) {}", speeds.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentally_api::{DeviceInfo, KnownDevice};

    fn known(id: &str, name: &str, set_up: bool, present: bool, active: bool) -> KnownDevice {
        KnownDevice {
            id: id.into(),
            name: name.into(),
            set_up,
            present,
            active,
            supported: true,
        }
    }

    #[test]
    fn device_list_marks_the_active_one_and_how_it_was_chosen() {
        let mut s = Status {
            devices: vec![
                known("au05", "Ulanzi Vibekey AU05", true, true, true),
                known("siri_remote", "Apple TV Siri Remote", false, false, false),
            ],
            device: Some(DeviceInfo {
                id: "au05".into(),
                name: "Ulanzi Vibekey AU05".into(),
                controls: vec![],
                lights: true,
                battery: true,
                settings: true,
                automatic: true,
            }),
            ..Default::default()
        };
        assert_eq!(
            device_list_lines(&s),
            [
                "Ulanzi Vibekey AU05: set up, connected  ← active (automatic)",
                "Apple TV Siri Remote: not set up, not connected"
            ]
        );
        s.device.as_mut().unwrap().automatic = false;
        assert!(device_list_lines(&s)[0].ends_with("← active (chosen)"));
    }

    #[test]
    fn device_list_from_an_old_daemon_is_just_the_au05() {
        let s = Status {
            connected: true,
            ..Default::default()
        };
        assert_eq!(
            device_list_lines(&s),
            ["Ulanzi Vibekey AU05: set up, connected  ← active (automatic)"]
        );
    }

    #[test]
    fn device_use_prints_the_name() {
        assert_eq!(device_name("au05"), "Ulanzi Vibekey AU05");
        assert_eq!(device_name("nope"), "nope");
    }

    #[test]
    fn parses_values() {
        assert_eq!(seconds("300"), Ok(300));
        assert_eq!(seconds("5m"), Ok(300));
        assert_eq!(seconds("2h"), Ok(7200));
        assert!(seconds("5x").is_err());
        assert_eq!(
            parse(Setting::Sleep, "never"),
            Ok(DeviceChange::SleepDelay(0))
        );
        assert_eq!(
            parse(Setting::Lights, "Active"),
            Ok(DeviceChange::LightsMode(LightsMode::Active))
        );
        assert!(parse(Setting::Standby, "2h").is_err());
        assert!(parse(Setting::Brightness, "21").is_err());
        assert_eq!(duration(3600), "1 h");
        assert_eq!(duration(300), "5 min");
    }

    #[test]
    fn breathing_levels_read_as_speeds() {
        assert_eq!(breathing([2; 4]), "4 of 6, 1.3 s per breath");
        assert_eq!(
            breathing([2, 4, 4, 4]),
            "2 of 6, 3.3 s per breath now; the keypad's own 4 of 6, 1.3 s per breath"
        );
        assert_eq!(
            breathing([2, 0, 5, 6]),
            "per LED (key 1, 2, 3, knob) 4, 6, 1, none"
        );
        assert_eq!(speed_text(6), "no breathing (level 6)");
    }
}
