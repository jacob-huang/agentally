//! agentally-menubar: the macOS menu bar indicator, the counterpart of the
//! GNOME top-bar extension. A mark per agent session (shape = which agent,
//! colour = its state, its one-character ID cut out inside), and a menu
//! with the keypad's battery and every agent; clicking an agent in Orca
//! brings its terminal to the front. It only reads agentallyd's socket.

// The view and the client are tested everywhere but used only on macOS.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

mod client;
mod front;
#[cfg(target_os = "macos")]
mod mac;
mod view;

fn main() {
    #[cfg(target_os = "macos")]
    std::process::exit(mac::main());
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("agentally-menubar is for macOS; on GNOME the top-bar extension shows the same");
        std::process::exit(2);
    }
}
