//! Menu items that run the `agentally` command: "Edit config…" (`agentally
//! config edit`, which creates the file if there is none and opens it in the
//! desktop's text editor) and "Quit agentally" (`agentally stop`).

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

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

/// Open the config file.
pub fn open_config() {
    if let Some(mut child) = spawn(&["config", "edit"]) {
        // Reaped on its own thread so it never lingers as a zombie.
        std::thread::spawn(move || child.wait());
    }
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
