//! Looks for a new release once in a while, asks, and starts the update only
//! when the user says so. The work is done by the `agentally` program next to
//! this one (`agentally update`); this module decides when to ask.

use std::path::PathBuf;
#[cfg(target_os = "macos")]
use std::process::Child;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::hub::{now_ms, Hub};

/// First look this long after the start: login is busy enough.
const FIRST: Duration = Duration::from_secs(60);
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Answer {
    Install,
    Later,
    Skip,
}

/// What the user said, kept across restarts.
#[derive(Debug, Clone, Default, PartialEq)]
struct State {
    /// Never ask about this version again.
    skip: Option<String>,
    /// Do not ask before this time (Unix, ms).
    not_before_ms: u64,
}

impl State {
    fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
        Some(base.join("agentally").join("updates.json"))
    }

    fn parse(text: &str) -> State {
        let v: Value = serde_json::from_str(text).unwrap_or_default();
        State {
            skip: v.get("skip").and_then(Value::as_str).map(str::to_owned),
            not_before_ms: v.get("not_before_ms").and_then(Value::as_u64).unwrap_or(0),
        }
    }

    fn load() -> State {
        State::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| State::parse(&t))
            .unwrap_or_default()
    }

    fn save(&self) {
        let Some(p) = State::path() else { return };
        let text = json!({ "skip": self.skip, "not_before_ms": self.not_before_ms }).to_string();
        let r = p
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&p, text));
        if let Err(e) = r {
            log!("updates: cannot save {}: {e}", p.display());
        }
    }

    fn should_ask(&self, version: &str, now_ms: u64) -> bool {
        // A time further away than we ever set means the clock was wrong.
        let wait = self.not_before_ms.saturating_sub(now_ms);
        self.skip.as_deref() != Some(version) && (wait == 0 || wait > DAY_MS)
    }

    fn answered(&mut self, a: Answer, version: &str, now_ms: u64) {
        if a == Answer::Skip {
            self.skip = Some(version.to_owned());
        }
        // Also after "install": if it fails, the next try is tomorrow.
        self.not_before_ms = now_ms + DAY_MS;
    }
}

pub fn spawn(hub: Arc<Hub>) {
    let cli = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("agentally")))
        .filter(|p| p.is_file());
    let Some(cli) = cli else { return };
    // Built from source: nothing to update.
    if !(cli.starts_with("/usr/bin") || cli.parent().is_some_and(|d| d.ends_with("Contents/MacOS")))
    {
        return;
    }
    thread::spawn(move || {
        let mut last_error: Option<String> = None;
        thread::sleep(FIRST);
        loop {
            let started = Instant::now();
            if hub.config().updates.check.is_some() {
                match look(&cli) {
                    Ok(v) => {
                        if last_error.take().is_some() {
                            log!("updates: checking again");
                        }
                        let state = State::load();
                        if hub.set_update(v.clone()) {
                            if let Some(v) = &v {
                                log!("updates: agentally {v} is available");
                            }
                        }
                        if let Some(v) = v.filter(|v| state.should_ask(v, now_ms())) {
                            ask_and_install(&cli, &v, state);
                        }
                    }
                    Err(e) => {
                        if last_error.as_deref() != Some(&e) {
                            log!("updates: {e}");
                            last_error = Some(e);
                        }
                    }
                }
            }
            // The interval may change meanwhile, and checking may be off.
            loop {
                thread::sleep(Duration::from_secs(60));
                match hub.config().updates.check {
                    Some(every) if started.elapsed() >= every => break,
                    _ => {}
                }
            }
        }
    });
}

/// The newer version, if there is one.
fn look(cli: &PathBuf) -> Result<Option<String>, String> {
    let out = Command::new(cli)
        .args(["update", "--check", "--json"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {}: {e}", cli.display()))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    parse_look(&out.stdout)
}

fn parse_look(json: &[u8]) -> Result<Option<String>, String> {
    let v: Value = serde_json::from_slice(json).map_err(|e| format!("unreadable answer: {e}"))?;
    if v.get("newer").and_then(Value::as_bool) != Some(true) {
        return Ok(None);
    }
    let latest = v
        .get("latest")
        .and_then(Value::as_str)
        .ok_or("answer without a version")?;
    Ok(Some(latest.to_owned()))
}

fn ask_and_install(cli: &PathBuf, version: &str, mut state: State) {
    let Some(answer) = ask(version) else {
        // No dialog possible here; a plain notification once a day.
        state.answered(Answer::Later, version, now_ms());
        state.save();
        return;
    };
    log!("updates: agentally {version}: {answer:?}");
    state.answered(answer, version, now_ms());
    state.save();
    if answer == Answer::Install {
        if let Err(e) = start_update(cli) {
            log!("updates: cannot start the update: {e}");
        }
    }
}

/// Wait for `child`, at most a day.
#[cfg(target_os = "macos")]
fn wait_a_day(mut child: Child) -> Option<String> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(DAY_MS) {
        match child.try_wait() {
            Ok(Some(_)) => {
                let out = child.wait_with_output().ok()?;
                return out
                    .status
                    .success()
                    .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned());
            }
            Ok(None) => thread::sleep(Duration::from_millis(500)),
            Err(_) => return None,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Some(String::new())
}

/// `None` if the question could not be shown.
#[cfg(target_os = "macos")]
fn ask(version: &str) -> Option<Answer> {
    let text = format!("agentally {version} is available (you have {}).\n\nInstall it now? The keypad pauses for a few seconds.", env!("CARGO_PKG_VERSION"));
    // "Later" is the default: the dialog may appear while you are typing.
    let script = "display dialog (item 1 of argv) with title \"agentally\" \
        buttons {\"Skip this version\", \"Later\", \"Install\"} default button \"Later\" with icon note";
    let child = Command::new("/usr/bin/osascript")
        .args(["-e", "on run argv", "-e", script, "-e", "end run", &text])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let said = wait_a_day(child)?;
    Some(
        said.strip_prefix("button returned:")
            .and_then(clicked)
            .unwrap_or(Answer::Later),
    )
}

#[cfg(not(target_os = "macos"))]
fn ask(version: &str) -> Option<Answer> {
    // A dialog, not a notification: GNOME folds a notification's buttons away.
    // Through systemd: agentallyd may have started before the desktop and not
    // know its display. A dialog left by a daemon that stopped goes first.
    const UNIT: &str = "agentally-ask";
    let _ = Command::new("systemctl")
        .args(["--user", "stop", UNIT])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let text = format!("--text=agentally {version} is available (you have {}).\n\nInstall it now? The keypad pauses for a few seconds.", env!("CARGO_PKG_VERSION"));
    let started = Instant::now();
    let out = Command::new("systemd-run")
        .args(["--user", "--quiet", "--collect", "--wait", "--pipe"])
        .arg(format!("--unit={UNIT}"))
        .args([
            "zenity",
            "--question",
            "--title=agentally",
            "--icon=software-update-available",
            &text,
        ])
        // With --switch there are only these buttons, and zenity prints the
        // one that was clicked. Its exit code does not tell a click on OK
        // from some failures, so it is not used.
        .args([
            "--switch",
            "--extra-button=Install",
            "--extra-button=Later",
            "--extra-button=Skip this version",
        ])
        .arg(format!("--timeout={}", DAY_MS / 1000))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let said = out
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    if let Some(a) = clicked(&said) {
        return Some(a);
    }
    if started.elapsed() > Duration::from_secs(2) {
        // Closed, or nobody answered.
        return Some(Answer::Later);
    }
    // No zenity or no display.
    let text = format!(
        "Version {version} is available. To install it, run in a terminal: agentally update"
    );
    let _ = Command::new("notify-send")
        .args(["-a", "agentally", "agentally update", &text])
        .stdin(Stdio::null())
        .status();
    None
}

/// Only an exact button name counts as an answer.
fn clicked(said: &str) -> Option<Answer> {
    match said {
        "Install" => Some(Answer::Install),
        "Later" => Some(Answer::Later),
        "Skip this version" => Some(Answer::Skip),
        _ => None,
    }
}

/// The update stops this daemon, so it must not run as part of it.
fn start_update(cli: &PathBuf) -> Result<(), String> {
    let args = ["update", "--yes", "--notify"];
    #[cfg(target_os = "macos")]
    let mut cmd = {
        use std::os::unix::process::CommandExt;
        let mut c = Command::new(cli);
        // launchd ends the job's process group with the job.
        c.args(args).process_group(0);
        c
    };
    #[cfg(not(target_os = "macos"))]
    let mut cmd = {
        // Its own unit: systemd ends everything in ours.
        let mut c = Command::new("systemd-run");
        c.args(["--user", "--collect", "--quiet", "--unit=agentally-update"])
            .arg(cli)
            .args(args);
        c
    };
    let mut child = cmd
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_once_a_day_and_never_about_a_skipped_version() {
        let t = 1_000 * DAY_MS;
        let mut s = State::default();
        assert!(s.should_ask("0.3.0", t));
        s.answered(Answer::Later, "0.3.0", t);
        assert!(!s.should_ask("0.3.0", t + DAY_MS / 2));
        assert!(s.should_ask("0.3.0", t + DAY_MS));
        s.answered(Answer::Skip, "0.3.0", t);
        assert!(!s.should_ask("0.3.0", t + 30 * DAY_MS));
        assert!(s.should_ask("0.3.1", t + DAY_MS));
        // Answered while the clock was far ahead.
        s.answered(Answer::Later, "0.3.1", t * 2);
        assert!(s.should_ask("0.3.1", t));
    }

    #[test]
    fn state_survives_a_restart_and_a_damaged_file() {
        let s = State {
            skip: Some("0.3.0".into()),
            not_before_ms: 5,
        };
        assert_eq!(
            State::parse(&json!({ "skip": s.skip, "not_before_ms": 5 }).to_string()),
            s
        );
        assert_eq!(State::parse("{"), State::default());
    }

    #[test]
    fn only_a_click_on_install_installs() {
        assert_eq!(clicked("Install"), Some(Answer::Install));
        for other in [
            "",
            "install",
            "Install\nLater",
            "Later",
            "Skip this version",
            "cannot open display",
        ] {
            assert_ne!(clicked(other), Some(Answer::Install), "{other}");
        }
    }

    #[test]
    fn reads_the_answer_of_the_cli() {
        assert_eq!(
            parse_look(br#"{"latest":"0.3.0","newer":true}"#),
            Ok(Some("0.3.0".into()))
        );
        assert_eq!(parse_look(br#"{"latest":"0.2.0","newer":false}"#), Ok(None));
        assert!(parse_look(b"").is_err());
    }
}
