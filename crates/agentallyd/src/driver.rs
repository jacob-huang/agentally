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
}

/// Whether agentallyd can drive this device id (only the AU05 so far).
pub fn has_driver(id: &str) -> bool {
    id == devices::AU05.id
}

/// Like [`driver_for`], for asking `present` only (no state loaded, nothing
/// logged).
pub fn probe_for(
    id: &str,
    engine: &crate::engine::Config,
    stop: &Arc<AtomicBool>,
) -> Option<Box<dyn Driver>> {
    has_driver(id).then(|| {
        Box::new(crate::au05::Au05::probe(engine.clone(), stop.clone())) as Box<dyn Driver>
    })
}

/// The driver for a device id, if it has one (see [`has_driver`]).
/// `engine` is the AU05's engine settings; `stop` tells a driver that an
/// interrupted read is a stop request, not a lost device.
pub fn driver_for(
    id: &str,
    engine: &crate::engine::Config,
    stop: &Arc<AtomicBool>,
) -> Option<Box<dyn Driver>> {
    has_driver(id)
        .then(|| Box::new(crate::au05::Au05::new(engine.clone(), stop.clone())) as Box<dyn Driver>)
}
