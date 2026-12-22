//! `agentallyd`: owns the AU05 receiver and serves events to local clients.

// First, so `log!` is in scope in every module below.
#[macro_use]
pub mod logline;

pub mod actions;
pub mod au05;
#[cfg(target_os = "macos")]
pub mod audioqueue;
pub mod device;
pub mod devsettings;
pub mod driver;
pub mod engine;
#[cfg(target_os = "macos")]
pub mod focus_macos;
pub mod gesture;
#[cfg_attr(target_os = "macos", path = "grab_macos.rs")]
pub mod grab;
pub mod hidutil;
pub mod hub;
pub mod input_access;
#[cfg_attr(target_os = "macos", path = "cgevent.rs")]
#[cfg_attr(not(target_os = "macos"), path = "uinput.rs")]
pub mod keyboard;
pub mod lights;
pub mod native;
pub mod orca;
pub mod picokey;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod picokey_driver;
pub mod procinfo;
pub mod repair;
pub mod selection;
pub mod server;
pub mod sessions;
pub mod siri_remote;
#[cfg(target_os = "linux")]
pub mod siri_remote_linux;
#[cfg(target_os = "macos")]
pub mod siri_remote_macos;
#[cfg(target_os = "macos")]
pub mod studio;
pub mod updates;
pub mod voice;
