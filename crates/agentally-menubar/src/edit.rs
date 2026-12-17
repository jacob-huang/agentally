//! Menu items that run the `agentally` command: "Configure with …"
//! (`agentally config agent`), "Fix with …" (`--fix`), "Show settings…"
//! (`agentally config summary --window`), the coding agent choice, the
//! device choice (`agentally device use`), "Set up …" (`agentally device
//! setup --window`), and "Quit agentally"
//! (`agentally stop`).

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};

use crate::view::Snapshot;

/// The `agentally` command installed next to this program (`/usr/bin`, the
/// app bundle's `Contents/MacOS`, a build's `target/…`), else from PATH.
fn agentally() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("agentally")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("agentally"))
}

/// Errors go to stderr: the menus have nowhere to show them.
fn spawn(args: &[&str]) -> Option<Child> {
    match Command::new(agentally())
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
    {
        Ok(child) => Some(child),
        Err(e) => {
            eprintln!("cannot run agentally {}: {e}", args.join(" "));
            None
        }
    }
}

/// Run and reap on its own thread, so it never lingers as a zombie.
fn run(args: &[&str]) {
    if let Some(mut child) = spawn(args) {
        std::thread::spawn(move || child.wait());
    }
}

/// Open the chosen coding agent, asked to help configure agentally (with no
/// agent installed, the settings).
pub fn configure() {
    run(&["config", "agent"]);
}

/// Open it asked to fix what agentally reports (`agentally fix`).
pub fn fix() {
    run(&["fix"]);
}

/// The settings in words, in a terminal.
pub fn show_settings() {
    run(&["config", "summary", "--window"]);
}

/// Where a fresh snapshot goes after the choice changes, so every menu shows
/// it at once.
static REFRESH: OnceLock<Mutex<Sender<Snapshot>>> = OnceLock::new();

pub fn on_change(tx: Sender<Snapshot>) {
    let _ = REFRESH.set(Mutex::new(tx));
}

/// Make `id` the agent "Configure with …" opens.
pub fn choose(id: &str) {
    let Some(agent) = agentally_api::agents::by_id(id) else {
        return;
    };
    if let Err(e) = agentally_api::agents::set_chosen(agent) {
        eprintln!("cannot remember the coding agent: {e}");
        return;
    }
    std::thread::spawn(|| {
        let snap = crate::client::snapshot();
        if let Some(tx) = REFRESH.get() {
            let _ = tx.lock().unwrap().send(snap);
        }
    });
}

/// Switch where dictation goes (`agentally voice deliver MODE`; "default"
/// goes back to the config). agentallyd announces it, and the menus follow.
pub fn deliver(mode: &str) {
    run(&["voice", "deliver", mode]);
}

/// Make `id` the active device (`agentally device use ID`; "auto" for
/// automatic). agentallyd announces it, and the menus follow; a refusal
/// goes to stderr, as with dictation.
pub fn use_device(id: &str) {
    run(&["device", "use", id]);
}

/// Pair and set up a device in a terminal (`agentally device setup ID
/// --window`); it activates the device on its first press.
pub fn setup_device(id: &str) {
    run(&["device", "setup", id, "--window"]);
}

/// Remove a device in a terminal (`agentally device remove ID --window`):
/// it asks for confirmation there.
pub fn remove_device(id: &str) {
    run(&["device", "remove", id, "--window"]);
}

/// Quit agentally until the next login: stop agentallyd and the
/// speech-to-text server, then exit. (On macOS `agentally stop` ends the menu
/// bar itself, last.)
pub fn quit() {
    let child = spawn(&["stop"]);
    std::thread::spawn(move || {
        if let Some(mut child) = child {
            let _ = child.wait();
        }
        std::process::exit(0);
    });
}
