//! `agentally stop` and `agentally start`: quit agentally until the next
//! login, as "Quit agentally" in the menus does, or start it again.
//!
//! Quitting stops agentallyd and the speech-to-text server and closes the
//! menus; the keypad goes back to its own key table (agentallyd hands it
//! back as it stops). The services start again at the next login. A quit
//! leaves a marker next to the socket ([`agentally_api::quit_marker`]) so
//! the menus hide instead of showing agentallyd as missing.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use agentally_api::{Message, Request};

/// agentallyd's version, if it answers.
fn answers(socket: &PathBuf) -> Option<String> {
    let (s, mut r) = crate::connect(socket, &Request::Ping).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok();
    match crate::read_msg(&mut r).ok()?.1 {
        Message::Pong { daemon, .. } => Some(daemon),
        _ => None,
    }
}

/// Wait until agentallyd answers (`true`) or stops answering (`false`).
fn wait_for(socket: &PathBuf, running: bool, limit: Duration) -> bool {
    let end = Instant::now() + limit;
    loop {
        if answers(socket).is_some() == running {
            return true;
        }
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let name = format!(
        "{} {}",
        cmd.get_program().to_string_lossy(),
        cmd.get_args()
            .map(|a| a.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
    );
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {name}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    Err(format!(
        "{name}: {}",
        err.trim().lines().last().unwrap_or("failed")
    ))
}

fn succeeds(cmd: &mut Command) -> bool {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn stop(socket: &PathBuf) -> Result<(), String> {
    // First, so the menus hide instead of showing agentallyd as missing.
    let marker = agentally_api::quit_marker(socket);
    if let Some(dir) = marker.parent() {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    std::fs::write(
        &marker,
        "agentally was quit; agentallyd removes this file when it starts\n",
    )
    .map_err(|e| format!("cannot write {}: {e}", marker.display()))?;
    platform::stop()?;
    if !wait_for(socket, false, Duration::from_secs(6)) {
        return Err(
            "agentallyd still answers: it was not started by the login services; stop it where it runs"
                .into(),
        );
    }
    println!("agentally is quit until the next login; the keypad uses its own keys.");
    println!("`agentally start` starts it again.");
    Ok(())
}

pub fn start(socket: &PathBuf) -> Result<(), String> {
    let was = answers(socket);
    let _ = std::fs::remove_file(agentally_api::quit_marker(socket));
    let result = platform::start().and_then(|()| {
        if wait_for(socket, true, Duration::from_secs(10)) {
            Ok(())
        } else {
            Err("agentallyd did not start; see `agentally check`".to_string())
        }
    });
    let text = match (&result, was) {
        (Ok(()), Some(v)) => format!("agentally {v} is already running."),
        (Ok(()), None) => format!(
            "agentally {} is running.",
            answers(socket).unwrap_or_default()
        ),
        (Err(e), _) => format!("agentally did not start: {e}"),
    };
    // Started from the app list: no terminal to print to.
    if std::io::stdin().is_terminal() {
        if result.is_ok() {
            println!("{text}");
        }
    } else {
        crate::update::desktop_notify(&text);
    }
    result
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// The program installed next to this one (`/usr/bin`, the app bundle, a
/// build's `target/…`), else from PATH.
fn sibling(name: &str) -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join(name)))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from(name))
}

/// Linux: whether this session shows tray icons (`agentally-tray`) rather
/// than the GNOME extension, as `agentally setup` decides.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn tray_session(display: bool, desktop: &str) -> bool {
    display && !desktop.split(':').any(|d| d.eq_ignore_ascii_case("GNOME"))
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;

    const DAEMON: &str = "agentallyd.service";
    /// Part of agentallyd.service: it stops and restarts with it.
    const WHISPER: &str = "agentally-whisper.service";

    fn systemctl(args: &[&str]) -> Result<(), String> {
        run(Command::new("systemctl").arg("--user").args(args))
    }

    fn is(state: &str, unit: &str) -> bool {
        succeeds(Command::new("systemctl").args(["--user", state, "--quiet", unit]))
    }

    pub fn stop() -> Result<(), String> {
        systemctl(&["stop", DAEMON])?;
        // Set up before 0.3.17 it was not part of agentallyd.service.
        if is("is-active", WHISPER) {
            systemctl(&["stop", WHISPER])?;
        }
        // The tray icons close by themselves when they see the quit.
        Ok(())
    }

    pub fn start() -> Result<(), String> {
        systemctl(&["start", DAEMON])?;
        // agentallyd pulls it in once `agentally setup` ran with 0.3.17 or
        // later; before, it was started at login only.
        if is("is-enabled", WHISPER) && !is("is-active", WHISPER) {
            systemctl(&["start", WHISPER])?;
        }
        let display =
            std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let tray = sibling("agentally-tray");
        if tray_session(display, &desktop) && (tray.is_absolute() || which(&tray)) {
            // A running one says so and exits; its own session, so closing
            // this terminal does not take it along.
            let mut cmd = Command::new("setsid");
            cmd.arg("-f").arg(&tray);
            if !succeeds(&mut cmd) {
                let _ = Command::new(&tray)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            }
        }
        Ok(())
    }

    fn which(name: &Path) -> bool {
        std::env::var_os("PATH")
            .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    const ID: &str = "io.github.jacob-huang.agentally";

    /// The daemon, speech-to-text, and last the menu bar: quitting from its
    /// menu ends the process that asked.
    fn labels() -> [String; 3] {
        [ID.into(), format!("{ID}-whisper"), format!("{ID}-menubar")]
    }

    fn domain() -> Result<String, String> {
        let out = Command::new("/usr/bin/id")
            .arg("-u")
            .output()
            .map_err(|e| format!("cannot run id: {e}"))?;
        Ok(format!(
            "gui/{}",
            String::from_utf8_lossy(&out.stdout).trim()
        ))
    }

    fn loaded(domain: &str, label: &str) -> bool {
        succeeds(Command::new("/bin/launchctl").args(["print", &format!("{domain}/{label}")]))
    }

    pub fn stop() -> Result<(), String> {
        let domain = domain()?;
        for label in labels() {
            if loaded(&domain, &label) {
                run(Command::new("/bin/launchctl").args(["bootout", &format!("{domain}/{label}")]))?;
            }
        }
        Ok(())
    }

    pub fn start() -> Result<(), String> {
        let domain = domain()?;
        let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
        let agents = Path::new(&home).join("Library/LaunchAgents");
        for label in labels() {
            let plist = agents.join(format!("{label}.plist"));
            if !plist.is_file() {
                continue;
            }
            if loaded(&domain, &label) {
                // Loaded but not running (the menu bar after "Hide until
                // next login"): start it; a running one is left alone.
                run(Command::new("/bin/launchctl")
                    .args(["kickstart", &format!("{domain}/{label}")]))?;
            } else {
                run(Command::new("/bin/launchctl")
                    .arg("bootstrap")
                    .arg(&domain)
                    .arg(&plist))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_icons_everywhere_but_gnome() {
        assert!(tray_session(true, "KDE"));
        assert!(tray_session(true, "X-Cinnamon"));
        assert!(tray_session(true, "sway"));
        assert!(!tray_session(true, "ubuntu:GNOME"));
        assert!(!tray_session(true, "GNOME"));
        assert!(!tray_session(false, "KDE"));
    }

    #[test]
    fn quit_marker_sits_next_to_the_socket() {
        let socket = Path::new("/run/user/1000/agentally/agentallyd.sock");
        assert_eq!(
            agentally_api::quit_marker(socket),
            Path::new("/run/user/1000/agentally/quit")
        );
    }
}
