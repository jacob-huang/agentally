//! The desktop indicators for agentallyd: the macOS menu bar indicator
//! (`agentally-menubar`) and the Linux tray icons for desktops other than
//! GNOME (`agentally-tray`; GNOME has its top-bar extension). Both show a
//! mark per agent session (shape = which agent, colour = its state, its
//! one-character ID cut out inside) and a menu with the keypad's battery and
//! every agent. A click brings an agent to the front: its Orca terminal
//! (through agentallyd) or the window it runs in.

// The view and the client are tested everywhere but used only on macOS
// and Linux.
#![cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]

pub mod client;
#[cfg(target_os = "linux")]
pub mod draw;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod edit;
pub mod front;
#[cfg(target_os = "linux")]
pub mod raise;
#[cfg(target_os = "linux")]
pub mod tray;
pub mod view;
