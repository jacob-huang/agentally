//! `vibekeyd`: owns the AU05 receiver and serves events to local clients.

pub mod actions;
#[cfg(target_os = "macos")]
pub mod audioqueue;
pub mod device;
pub mod engine;
#[cfg(target_os = "macos")]
pub mod focus_macos;
pub mod gesture;
#[cfg_attr(target_os = "macos", path = "grab_macos.rs")]
pub mod grab;
pub mod hub;
#[cfg_attr(target_os = "macos", path = "cgevent.rs")]
#[cfg_attr(not(target_os = "macos"), path = "uinput.rs")]
pub mod keyboard;
pub mod lights;
pub mod native;
pub mod orca;
pub mod repair;
pub mod server;
pub mod sessions;
#[cfg(target_os = "macos")]
pub mod studio;
pub mod updates;
pub mod voice;
