//! `agentally fix-lights`: for a keypad whose lights stay dark while it works
//! otherwise (docs/PROTOCOL.md, "Stuck lights"). Lights the keys, then tries
//! the daemon's fixed repair steps one at a time and asks after each whether
//! the lights are back. Everything the keypad reported is saved to a file, so
//! one real failure tells us which fix to build into agentallyd.

use std::fs;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;

use agentally_api::{AgentState, Message, RepairStep, Request, Status};

use crate::{connect, read_msg, simple};

const SOURCE: &str = "agentally";
const ID: &str = "fix-lights";

/// The steps after the snapshot, mildest first, with what the user sees.
const STEPS: [(RepairStep, &str); 4] = [
    (RepairStep::Rewrite, "Writing each light's effect again."),
    (
        RepairStep::ModeCycle,
        "Turning the lighting mode off and on again.",
    ),
    (
        RepairStep::OnlineCycle,
        "Telling the keypad the computer went away and came back.",
    ),
    (RepairStep::Reboot, "Sending the keypad's restart command."),
];

pub fn run(path: &PathBuf) -> Result<(), String> {
    let st = status(path)?;
    if !st.connected {
        return Err("the receiver is not connected".into());
    }
    if st.key_unit_online != Some(true) {
        return Err("the keypad is not online: press a key to wake it, then run this again".into());
    }
    let file = report_path();
    let mut report = Report::new(file.clone())?;
    report.line(&format!("# agentally fix-lights, {}", now_text()));
    report.status("before", &st);

    println!("Saving what the keypad reports to {}", file.display());
    report.frames("snapshot before", step(path, RepairStep::Snapshot)?);

    set_session(path, Some(AgentState::Listening))?;
    std::thread::sleep(Duration::from_secs(2));
    println!();
    println!(
        "The bottom key, the middle key and the knob should now be lit (the top key never is)."
    );
    let result = (|| -> Result<Option<RepairStep>, String> {
        if ask("Are they lit?")? {
            report.line("lit before any step: nothing to fix");
            return Ok(None);
        }
        report.line("not lit before any step");
        for (s, what) in STEPS {
            println!("{what}");
            report.frames(s.name(), step(path, s)?);
            std::thread::sleep(Duration::from_secs(1));
            let lit = ask("Are the bottom key, the middle key and the knob lit now?")?;
            report.line(&format!(
                "after {}: {}",
                s.name(),
                if lit { "lit" } else { "still dark" }
            ));
            if lit {
                return Ok(Some(s));
            }
        }
        Ok(None)
    })();
    let end = set_session(path, None);
    if let Ok(frames) = step(path, RepairStep::Snapshot) {
        report.frames("snapshot after", frames);
    }
    if let Ok(st) = status(path) {
        report.status("after", &st);
    }
    let fixed = result?;
    end?;
    println!();
    match fixed {
        Some(s) => {
            report.line(&format!("FIXED BY {}", s.name()));
            println!("Fixed by step \"{}\".", s.name());
        }
        None if report.said_lit_first => println!("The lights work; nothing was changed."),
        None => {
            report.line("NOT FIXED");
            println!("No step brought the lights back. Unplug the keypad's charging cable, turn the keypad off, wait 15 seconds and turn it on again; that has always worked so far. With the cable in, the switch does not turn it off.");
        }
    }
    println!("Report: {}", file.display());
    println!("It holds the keypad's settings and serial number; nothing was sent anywhere.");
    Ok(())
}

fn status(path: &PathBuf) -> Result<Status, String> {
    match simple(path, &Request::Status)? {
        Message::Status { status } => Ok(status),
        other => Err(format!("unexpected reply {other:?}")),
    }
}

fn set_session(path: &PathBuf, state: Option<AgentState>) -> Result<(), String> {
    let (source, id) = (SOURCE.to_owned(), ID.to_owned());
    let req = match state {
        Some(state) => Request::SessionUpdate {
            source,
            id,
            state,
            cwd: None,
            event: None,
        },
        None => Request::SessionEnd { source, id },
    };
    match simple(path, &req)? {
        Message::Ok => Ok(()),
        other => Err(format!("unexpected reply {other:?}")),
    }
}

fn step(path: &PathBuf, s: RepairStep) -> Result<Vec<String>, String> {
    let (sock, mut r) = connect(path, &Request::LightsRepair { step: s })?;
    sock.set_read_timeout(Some(Duration::from_secs(40))).ok();
    match read_msg(&mut r)?.1 {
        Message::Frames { frames } => Ok(frames),
        Message::Error { message } => Err(format!("step {}: {message}", s.name())),
        other => Err(format!(
            "unexpected reply {other:?} (is agentallyd older than this agentally?)"
        )),
    }
}

fn ask(q: &str) -> Result<bool, String> {
    let stdin = std::io::stdin();
    loop {
        print!("{q} [y/n] ");
        std::io::stdout().flush().ok();
        let mut line = String::new();
        if stdin
            .lock()
            .read_line(&mut line)
            .map_err(|e| e.to_string())?
            == 0
        {
            return Err("no answer (stdin closed)".into());
        }
        match line.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => println!("Please answer y or n."),
        }
    }
}

/// Next to the daemon's log on macOS, in the state directory elsewhere.
fn report_path() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into()));
    let dir = if cfg!(target_os = "macos") {
        home.join("Library/Logs/agentally")
    } else {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/state"))
            .join("agentally")
    };
    dir.join(format!(
        "fix-lights-{}.txt",
        now_text().replace([' ', ':'], "-")
    ))
}

fn now_text() -> String {
    std::process::Command::new("date")
        .arg("+%Y-%m-%d %H:%M:%S")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            secs.to_string()
        })
}

struct Report {
    file: fs::File,
    said_lit_first: bool,
}

impl Report {
    fn new(path: PathBuf) -> Result<Report, String> {
        if let Some(d) = path.parent() {
            fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let file = fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Report {
            file,
            said_lit_first: false,
        })
    }

    fn line(&mut self, l: &str) {
        if l.starts_with("lit before any step") {
            self.said_lit_first = true;
        }
        let _ = writeln!(self.file, "{l}");
    }

    fn status(&mut self, label: &str, s: &Status) {
        let fx = |v: Option<[u8; 4]>| v.map_or("?".into(), |v| format!("{v:?}"));
        self.line(&format!(
            "status {label}: daemon {}, receiver {}, key unit {} {}, mode {:?}, lighting mode {:?}, lights {}, agent {:?}, battery {:?}",
            s.daemon,
            s.receiver_firmware.as_deref().unwrap_or("?"),
            s.key_unit_firmware.as_deref().unwrap_or("?"),
            match s.key_unit_online {
                Some(true) => "online",
                Some(false) => "offline",
                None => "unknown",
            },
            s.mode,
            s.lighting_mode,
            fx(s.lights),
            s.agent_state,
            s.battery,
        ));
    }

    fn frames(&mut self, label: &str, frames: Vec<String>) {
        self.line(&format!("## {label}"));
        for f in frames {
            self.line(&f);
        }
    }
}
