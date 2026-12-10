//! `vibekeyd`: owns the AU05 receiver and serves events to local clients.

pub mod actions;
pub mod device;
pub mod engine;
pub mod gesture;
pub mod hub;
pub mod lights;
pub mod server;
pub mod sessions;
#[cfg(target_os = "macos")]
pub mod studio;
#[cfg(target_os = "macos")]
pub mod audioqueue;
#[cfg(target_os = "macos")]
pub mod focus_macos;
#[cfg_attr(target_os = "macos", path = "cgevent.rs")]
#[cfg_attr(not(target_os = "macos"), path = "uinput.rs")]
pub mod keyboard;
#[cfg_attr(target_os = "macos", path = "grab_macos.rs")]
pub mod grab;
pub mod native;
pub mod orca;
pub mod updates;
pub mod voice;
