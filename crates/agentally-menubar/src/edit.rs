//! "Edit config…" in the menus: `agentally config edit`, which creates the
//! file if there is none and opens it in the desktop's text editor.

use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The `agentally` command installed next to this program (`/usr/bin`, the
/// app bundle's `Contents/MacOS`, a build's `target/…`), else from PATH.
fn agentally() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("agentally")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("agentally"))
}

/// Open the config file; errors go to stderr (the menus have nowhere to show
/// them).
pub fn open_config() {
    match Command::new(agentally())
        .args(["config", "edit"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
    {
        // Reaped on its own thread so it never lingers as a zombie.
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => eprintln!("cannot run agentally config edit: {e}"),
    }
}
