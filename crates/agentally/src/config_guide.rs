//! `agentally config guide`, `config check --json` and `config edit`: what a
//! coding agent needs to configure agentally for the user, and the file
//! opened for a person from the menus.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use agentally_api::{devices, Message, Request, Status};
use agentally_config::Config;
use serde_json::{json, Value};

use crate::hooks;

/// The fixed part of the guide; [`guide`] adds this computer's setup.
const GUIDE: &str = include_str!("config_guide.md");

/// agentallyd looks at the file once a second; a check right after a save
/// waits this long from the save so the answer is about the new file.
const DAEMON_RELOAD: Duration = Duration::from_millis(1500);

fn daemon_status(socket: &PathBuf) -> Option<Status> {
    match crate::simple(socket, &Request::Status) {
        Ok(Message::Status { status }) => Some(status),
        _ => None,
    }
}

/// The file's text, `None` if there is none.
fn read(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// `config check --json`: is the file valid, and does the running daemon
/// use it?
pub fn check(socket: &PathBuf, path: &Path) -> Value {
    let (exists, error) = match read(path) {
        Ok(None) => (false, None),
        Ok(Some(text)) => (true, Config::parse(Some(&text)).err()),
        Err(e) => (true, Some(e)),
    };
    let ok = error.is_none();
    if let Some(age) = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
    {
        if age < DAEMON_RELOAD {
            std::thread::sleep(DAEMON_RELOAD - age);
        }
    }
    let status = daemon_status(socket);
    let same_file = |s: &Status| {
        s.config_path
            .as_deref()
            .is_some_and(|p| Path::new(p) == path)
    };
    let applied = status
        .as_ref()
        .map(|s| ok && same_file(s) && s.config_error.is_none());
    let note = match &status {
        None => Some("agentallyd is not running; `agentally check` says why".to_owned()),
        Some(s) if !same_file(s) => Some(format!(
            "agentallyd reads another file: {}",
            s.config_path.as_deref().unwrap_or("none")
        )),
        Some(s) if ok && s.config_error.is_some() => {
            Some("agentallyd has not read the file again yet; check again".to_owned())
        }
        _ => None,
    };
    json!({
        "path": path.display().to_string(),
        "exists": exists,
        "ok": ok,
        "error": error,
        "applied": applied,
        "daemon_error": status.as_ref().and_then(|s| s.config_error.clone()),
        "note": note,
    })
}

/// The settings in the user's file: its lines without comments.
fn settings(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .collect()
}

/// This computer: versions, the file and what is in it, the daemon, the
/// keypad and the agent hooks.
pub(crate) fn this_computer(socket: &PathBuf, path: &Path) -> String {
    let mut out = String::from("\n## This computer\n\n");
    let mut line = |s: String| {
        out.push_str("- ");
        out.push_str(&s);
        out.push('\n');
    };
    line(format!(
        "agentally {} on {} ({})",
        env!("CARGO_PKG_VERSION"),
        if cfg!(target_os = "macos") {
            "macOS"
        } else {
            "Linux"
        },
        std::env::consts::ARCH
    ));
    let text = read(path);
    line(match &text {
        Ok(None) => format!(
            "Config file: {} does not exist yet, so the built-in defaults apply. \
             Create it with only the settings that change.",
            path.display()
        ),
        Ok(Some(t)) => match Config::parse(Some(t)) {
            Ok(_) => format!("Config file: {} (valid)", path.display()),
            Err(e) => format!("Config file: {} is INVALID: {e}", path.display()),
        },
        Err(e) => format!("Config file: {e}"),
    });
    match daemon_status(socket) {
        None => line("agentallyd: not running (`agentally check` says why)".into()),
        Some(s) => {
            line(format!(
                "agentallyd {}: {}",
                s.daemon,
                match (&s.config_error, &s.config_path) {
                    (Some(e), _) =>
                        format!("NOT applying the file, previous config in effect: {e}"),
                    (None, Some(p)) if Path::new(p).exists() => format!("uses {p}"),
                    _ => "built-in defaults".into(),
                }
            ));
            line(device_line(&s));
            line(format!(
                "Bindings now: {} (focused application: {})",
                s.profile
                    .as_deref()
                    .map_or("base".to_owned(), |p| format!("profile {p}")),
                s.focus_app.as_deref().unwrap_or("not known")
            ));
            if let Some(d) = &s.voice_deliver {
                line(format!("Voice delivery: {d}"));
            }
            line(format!("Agent sessions now: {}", s.sessions));
        }
    }
    let agents: Vec<String> = hooks::states()
        .into_iter()
        .map(|(a, state, _)| format!("{} {state}", a.name()))
        .collect();
    line(format!(
        "Agent hooks: {}",
        if agents.is_empty() {
            "no supported agent found".to_owned()
        } else {
            agents.join(", ")
        }
    ));
    if let Ok(Some(t)) = &text {
        let lines = settings(t);
        if lines.is_empty() {
            out.push_str("\nThe user's file has no settings yet.\n");
        } else {
            out.push_str("\nThe user's settings (their file without comments):\n\n");
            for l in lines {
                out.push_str("    ");
                out.push_str(l);
                out.push('\n');
            }
        }
    }
    out
}

/// The active device's line of "This computer".
fn device_line(s: &Status) -> String {
    let name = s
        .device
        .as_ref()
        .map_or(devices::AU05.name, |d| d.name.as_str());
    let au05 = s.device.as_ref().is_none_or(|d| d.id == devices::AU05.id);
    if !s.connected {
        return match &s.conflict {
            Some(c) => format!("{name}: {c}"),
            None if au05 => format!("{name}: receiver not connected"),
            None => format!("{name}: not connected"),
        };
    }
    let battery = s
        .battery
        .as_ref()
        .and_then(|b| b.percent)
        .map_or(String::new(), |p| format!(", battery {p}%"));
    match s.key_unit_online {
        Some(false) if au05 => {
            format!("{name}: receiver connected, keypad off or asleep{battery}")
        }
        Some(false) => format!("{name}: off or asleep{battery}"),
        _ => format!("{name}: connected{battery}"),
    }
}

/// `config guide`.
pub fn guide(socket: &PathBuf, path: &Path) -> String {
    format!("{GUIDE}{}", this_computer(socket, path))
}

/// Open the file in the desktop's text editor; returns once it is handed
/// over.
pub fn open_in_editor(path: &Path) -> Result<(), String> {
    let (prog, args): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("open", &["-t"])
    } else {
        ("xdg-open", &[])
    };
    let status = std::process::Command::new(prog)
        .args(args)
        .arg(path)
        .stdin(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("cannot run {prog}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{prog} could not open {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every TOML example in the guide (indented blocks) must be a valid
    /// config, so the guide cannot drift from what agentallyd accepts.
    #[test]
    fn the_guide_recipes_are_valid_config() {
        let mut blocks = vec![];
        let mut cur = String::new();
        for l in GUIDE.lines() {
            if let Some(code) = l.strip_prefix("    ") {
                cur.push_str(code);
                cur.push('\n');
            } else if !cur.is_empty() {
                blocks.push(std::mem::take(&mut cur));
            }
        }
        assert!(blocks.len() >= 4, "{blocks:?}");
        for b in blocks {
            if let Err(e) = Config::parse(Some(&b)) {
                panic!("guide example does not parse: {e}\n{b}");
            }
        }
    }

    /// The prompt users paste reads the same everywhere it is printed.
    #[test]
    fn the_agent_prompt_is_the_same_everywhere() {
        let prompt = agentally_config::AGENT_PROMPT;
        for (name, text) in [
            ("README.md", include_str!("../../../README.md")),
            ("docs/CONFIG.md", include_str!("../../../docs/CONFIG.md")),
            (
                "packaging/setup.sh",
                include_str!("../../../packaging/setup.sh"),
            ),
        ] {
            assert!(
                text.contains(prompt),
                "{name} does not have the prompt {prompt:?}"
            );
        }
        assert!(GUIDE.contains("agentally config check --json"));
    }

    fn remote_status() -> Status {
        Status {
            device: Some(agentally_api::DeviceInfo {
                id: devices::SIRI_REMOTE.id.into(),
                name: devices::SIRI_REMOTE.name.into(),
                controls: vec![],
                lights: false,
                battery: true,
                settings: false,
                automatic: false,
            }),
            ..Status::default()
        }
    }

    #[test]
    fn device_line_words_the_non_au05_states() {
        let mut s = remote_status();
        assert_eq!(device_line(&s), "Apple TV Siri Remote: not connected");
        s.connected = true;
        s.key_unit_online = Some(false);
        assert_eq!(device_line(&s), "Apple TV Siri Remote: off or asleep");
        s.key_unit_online = None;
        assert_eq!(device_line(&s), "Apple TV Siri Remote: connected");
        // No device object: an older daemon, the AU05.
        let old = Status::default();
        assert_eq!(
            device_line(&old),
            "Ulanzi Vibekey AU05: receiver not connected"
        );
    }

    #[test]
    fn settings_leave_out_comments_and_blank_lines() {
        assert_eq!(
            settings("# a\n\n[gestures]\n  # b\nhold_ms = 600 # c\n"),
            vec!["[gestures]", "hold_ms = 600 # c"]
        );
    }
}
