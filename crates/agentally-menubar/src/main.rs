//! agentally-menubar: the macOS menu bar indicator, the counterpart of the
//! GNOME top-bar extension. A mark per agent session (shape = which agent,
//! colour = its state, its one-character ID cut out inside), and a menu
//! with the keypad's battery and every agent; clicking an agent in Orca
//! brings its terminal to the front. It only reads agentallyd's socket.

#![cfg_attr(not(target_os = "macos"), allow(unused_imports))]

// The shared parts, as `crate::client` and so on for `mac`.
#[cfg(target_os = "macos")]
pub(crate) use agentally_menubar::edit;
#[allow(unused_imports)]
pub(crate) use agentally_menubar::{client, front, view};
#[cfg(target_os = "macos")]
mod mac;

fn main() {
    #[cfg(target_os = "macos")]
    std::process::exit(mac::main());
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!(
            "agentally-menubar is for macOS; on Linux, agentally-tray (or GNOME's top-bar extension) shows the same"
        );
        std::process::exit(2);
    }
}
