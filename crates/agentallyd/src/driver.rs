//! The boundary between the device-neutral loop (`device.rs`) and one kind
//! of device. A driver owns its device's I/O and reports inputs by control
//! name; gestures, bindings, voice and sessions stay in the loop.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agentally_api::devices::{self, DeviceKind};
use agentally_api::{AgentState, Status};

use crate::device::Settings;
use crate::hub::Hub;

/// How long one [`Driver::poll`] may wait for input.
pub const POLL: Duration = Duration::from_millis(20);

/// One input from the active device, by control name (the device catalog's
/// names in `agentally_api::devices`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Press(&'static str),
    Release(&'static str),
    /// A turning control moved `delta` steps (+ clockwise).
    Turn(&'static str, i32),
    /// Held controls' releases won't come (device gone or handed back).
    Lost,
}

/// One kind of device, driven from the device thread.
pub trait Driver {
    fn kind(&self) -> &'static DeviceKind;
    /// Whether the device is attached, without opening it.
    fn present(&mut self) -> bool;
    /// Open if attached. Ok(false) while absent (caller waits RETRY).
    /// Err: it cannot be opened now; the text is logged unless stopping.
    fn open(&mut self, hub: &Hub) -> Result<bool, String>;
    fn is_open(&self) -> bool;
    /// Service the device for up to [`POLL`]; inputs in arrival order.
    /// Err: it went away (the driver is closed again); the text is logged
    /// unless stopping.
    fn poll(&mut self, hub: &Hub, now: Instant, out: &mut Vec<Input>) -> Result<(), String>;
    fn configure(&mut self, cfg: &agentally_config::Config, settings: &Settings);
    /// Show the most urgent agent state; no-op without lights.
    fn show(&mut self, cfg: &agentally_config::Config, agent: AgentState);
    /// Fill connected, battery and the device's own Status fields.
    fn fill_status(&self, s: &mut Status);
    /// Give the device back as found (AU05: restore lights, hand back).
    fn release(&mut self, hub: &Hub);
    /// Unpair this device in the OS, if it is paired (`device.remove`).
    /// Err: it is still paired; the text is the request's answer. By
    /// default there is nothing to unpair.
    fn unpair(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// Whether the OS answered at the last look (`present`) and lists no
    /// paired unit: the device was unpaired some other way. Never true when
    /// the OS did not answer.
    fn unpaired(&self) -> bool {
        false
    }
}

/// Whether agentallyd can drive this device id: the AU05, and the Siri
/// Remote and the PicoKey on Linux and macOS.
pub fn has_driver(id: &str) -> bool {
    id == devices::AU05.id
        || (cfg!(any(target_os = "linux", target_os = "macos"))
            && (id == devices::SIRI_REMOTE.id || id == devices::PICOKEY.id))
}

/// Like [`driver_for`], for asking `present` only (no state loaded, nothing
/// logged).
pub fn probe_for(
    id: &str,
    engine: &crate::engine::Config,
    stop: &Arc<AtomicBool>,
) -> Option<Box<dyn Driver>> {
    if id == devices::AU05.id {
        return Some(Box::new(crate::au05::Au05::probe(
            engine.clone(),
            stop.clone(),
        )));
    }
    #[cfg(target_os = "linux")]
    if id == devices::SIRI_REMOTE.id {
        return Some(Box::new(crate::siri_remote_linux::SiriRemote::probe()));
    }
    #[cfg(target_os = "macos")]
    if id == devices::SIRI_REMOTE.id {
        return Some(Box::new(crate::siri_remote_macos::SiriRemote::probe()));
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if id == devices::PICOKEY.id {
        return Some(Box::new(crate::picokey_driver::PicoKey::probe()));
    }
    None
}

/// The driver for a device id, if it has one (see [`has_driver`]).
/// `engine` is the AU05's engine settings; `stop` tells a driver that an
/// interrupted read is a stop request, not a lost device.
pub fn driver_for(
    id: &str,
    engine: &crate::engine::Config,
    stop: &Arc<AtomicBool>,
) -> Option<Box<dyn Driver>> {
    if id == devices::AU05.id {
        return Some(Box::new(crate::au05::Au05::new(
            engine.clone(),
            stop.clone(),
        )));
    }
    #[cfg(target_os = "linux")]
    if id == devices::SIRI_REMOTE.id {
        return Some(Box::new(crate::siri_remote_linux::SiriRemote::new(
            stop.clone(),
        )));
    }
    #[cfg(target_os = "macos")]
    if id == devices::SIRI_REMOTE.id {
        return Some(Box::new(crate::siri_remote_macos::SiriRemote::new(
            stop.clone(),
        )));
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if id == devices::PICOKEY.id {
        return Some(Box::new(crate::picokey_driver::PicoKey::new(stop.clone())));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drivers_match_has_driver() {
        let (engine, stop) = (
            crate::engine::Config::default(),
            Arc::new(AtomicBool::new(false)),
        );
        for d in devices::ALL {
            assert_eq!(
                probe_for(d.id, &engine, &stop).is_some(),
                has_driver(d.id),
                "{}",
                d.id
            );
        }
        // The AU05's real driver reads its state file, so only the remote's.
        assert_eq!(
            driver_for("siri_remote", &engine, &stop).is_some(),
            has_driver("siri_remote")
        );
        assert!(has_driver("au05"));
        assert_eq!(
            has_driver("picokey"),
            cfg!(any(target_os = "linux", target_os = "macos"))
        );
        assert_eq!(
            driver_for("picokey", &engine, &stop).is_some(),
            has_driver("picokey")
        );
        assert_eq!(
            has_driver("siri_remote"),
            cfg!(any(target_os = "linux", target_os = "macos"))
        );
    }
}
