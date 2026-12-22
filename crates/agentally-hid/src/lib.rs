//! hidapi transport for the AU05 vendor channel.
//!
//! One [`Transport`] is the receiver's interface 3 (usage page `0xFFFC`). Every method is synchronous and blocking,
//! meant to be called in turn from one dedicated device thread; nothing writes to the device from a callback.
//!
//! Platform backends: Linux uses the pure-Rust hidraw implementation (no libudev needed), macOS uses IOKit
//! (hidapi calls `IOHIDDeviceOpen` per device, not the all-or-nothing `IOHIDManagerOpen`),
//! Windows uses native HID. Windows requires output reports as long as the descriptor says, so a full 64 bytes always goes on the wire.

#![forbid(unsafe_code)]

use std::ffi::CString;
use std::fmt;
use std::time::{Duration, Instant};

use agentally_proto::frame::{self, Plaintext};
use agentally_proto::{keyconfig, status, Battery, KeyConfigReply, KeyEntry};

pub use hidapi::HidApi;

/// Transport error.
#[derive(Debug)]
pub enum Error {
    /// An error reported by hidapi.
    Hid(hidapi::HidError),
    /// No vendor-channel interface of an AU05 receiver was found.
    NoDevice,
    /// No matching reply arrived within the time allowed.
    Timeout,
    /// The reply is malformed.
    Protocol(agentally_proto::Error),
    /// What was read back after a write differs from what was written.
    ReadbackMismatch {
        /// The entries that were to be written.
        expected: Vec<KeyEntry>,
        /// The entries the device actually stored.
        actual: Vec<KeyEntry>,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Hid(e) => f.write_str(&format!("HID error: {e}")),
            Error::NoDevice => f.write_str("AU05 receiver not found (no vendor-channel interface)"),
            Error::Timeout => f.write_str("The device did not reply in time"),
            Error::Protocol(e) => f.write_str(&format!("Protocol error: {e}")),
            Error::ReadbackMismatch { expected, actual } => f.write_str(&format!(
                "Read-back after write does not match: expected {expected:?}, got {actual:?}"
            )),
        }
    }
}

impl std::error::Error for Error {}

impl From<hidapi::HidError> for Error {
    fn from(e: hidapi::HidError) -> Self {
        Error::Hid(e)
    }
}

impl From<agentally_proto::Error> for Error {
    fn from(e: agentally_proto::Error) -> Self {
        Error::Protocol(e)
    }
}

/// A vendor-channel interface that can be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceId {
    /// hidapi device path (an opaque, platform-specific string).
    pub path: CString,
    /// USB serial number; tells receivers apart when there are several.
    pub serial: Option<String>,
    /// USB interface number; the vendor channel is 3.
    pub interface: i32,
    /// Usage page; the vendor channel is `0xFFFC`. 0 when a backend cannot enumerate it.
    pub usage_page: u16,
}

impl DeviceId {
    fn from_info(info: &hidapi::DeviceInfo) -> DeviceId {
        DeviceId {
            path: info.path().to_owned(),
            serial: info.serial_number().map(str::to_owned),
            interface: info.interface_number(),
            usage_page: info.usage_page(),
        }
    }

    /// Whether this is the vendor channel: by usage page first, falling back to the interface number on backends that cannot enumerate usage pages.
    fn is_vendor_channel(info: &hidapi::DeviceInfo) -> bool {
        info.vendor_id() == agentally_proto::VENDOR_ID
            && info.product_id() == agentally_proto::PRODUCT_ID
            && (info.usage_page() == agentally_proto::VENDOR_USAGE_PAGE
                || (info.usage_page() == 0 && info.interface_number() == 3))
    }
}

/// List every AU05 vendor-channel interface.
pub fn enumerate(api: &HidApi) -> Vec<DeviceId> {
    api.device_list()
        .filter(|info| DeviceId::is_vendor_channel(info))
        .map(DeviceId::from_info)
        .collect()
}

/// Why [`send_feature`] failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeatureError {
    /// No HID device with that vendor and product.
    NotFound,
    /// The device is there, but this user may not open it (Linux: the
    /// permissions of its `hidraw` node). Also what
    /// [`InputReader::open_interface`] answers for that.
    NoAccess(String),
    /// Anything else, as hidapi put it.
    Failed(String),
}

impl fmt::Display for FeatureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FeatureError::NotFound => f.write_str("no such HID device"),
            FeatureError::NoAccess(e) | FeatureError::Failed(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for FeatureError {}

/// Send one feature report (report id first) to the first HID device with
/// this vendor and product id.
pub fn send_feature(vendor: u16, product: u16, report: &[u8]) -> Result<(), FeatureError> {
    let api = HidApi::new().map_err(|e| FeatureError::Failed(e.to_string()))?;
    let info = api
        .device_list()
        .find(|d| d.vendor_id() == vendor && d.product_id() == product)
        .ok_or(FeatureError::NotFound)?;
    let device = api
        .open_path(info.path())
        .map_err(|e| open_error(info, e))?;
    device
        .send_feature_report(report)
        .map_err(|e| FeatureError::Failed(e.to_string()))
}

/// Why opening `info` failed. hidapi words open failures as text; ask the
/// file system (a device node on Linux) whether it was the permissions.
fn open_error(info: &hidapi::DeviceInfo, e: hidapi::HidError) -> FeatureError {
    let denied = info.path().to_str().ok().is_some_and(|p| {
        std::fs::OpenOptions::new()
            .write(true)
            .open(p)
            .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
    });
    if denied {
        FeatureError::NoAccess(e.to_string())
    } else {
        FeatureError::Failed(e.to_string())
    }
}

/// (interface number, usage page, usage) of each entry.
fn entries(list: &[&hidapi::DeviceInfo]) -> Vec<(i32, u16, u16)> {
    list.iter()
        .map(|d| (d.interface_number(), d.usage_page(), d.usage()))
        .collect()
}

/// Which of one device's HID entries (interface number, usage page, usage)
/// is its `usage` collection: one on `interface` if there is one, else the
/// first. None without such a collection, so another device that shares
/// generic vendor and product ids is not taken for it. Linux lists an
/// interface once, with its first collection; macOS lists every top-level
/// collection; either may report no interface number (-1).
fn pick(entries: &[(i32, u16, u16)], interface: i32, usage: (u16, u16)) -> Option<usize> {
    let has = |e: &(i32, u16, u16)| (e.1, e.2) == usage;
    entries
        .iter()
        .position(|e| has(e) && e.0 == interface)
        .or_else(|| entries.iter().position(has))
}

/// Whether a device with this vendor and product id and a `usage`
/// collection is attached: one on `interface`, or any if none is there.
pub fn present_interface(vendor: u16, product: u16, interface: i32, usage: (u16, u16)) -> bool {
    HidApi::new().is_ok_and(|api| {
        let ours: Vec<_> = api
            .device_list()
            .filter(|d| d.vendor_id() == vendor && d.product_id() == product)
            .collect();
        pick(&entries(&ours), interface, usage).is_some()
    })
}

/// Whether any HID device with this vendor and product id is attached.
pub fn present(vendor: u16, product: u16) -> bool {
    HidApi::new().is_ok_and(|api| {
        api.device_list()
            .any(|d| d.vendor_id() == vendor && d.product_id() == product)
    })
}

/// One HID device's input reports, read as they come (report id first).
pub struct InputReader {
    device: hidapi::HidDevice,
    path: String,
}

impl fmt::Debug for InputReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InputReader")
    }
}

impl InputReader {
    /// Open the first device with this vendor and product id whose top-level
    /// collection is `usage_page`/`usage`; `Ok(None)` when there is none.
    /// On macOS hidapi opens it exclusively (seize).
    pub fn open(
        vendor: u16,
        product: u16,
        usage_page: u16,
        usage: u16,
    ) -> Result<Option<InputReader>, String> {
        let api = HidApi::new().map_err(|e| e.to_string())?;
        let Some(info) = api.device_list().find(|d| {
            d.vendor_id() == vendor
                && d.product_id() == product
                && d.usage_page() == usage_page
                && d.usage() == usage
        }) else {
            return Ok(None);
        };
        let device = api.open_path(info.path()).map_err(|e| e.to_string())?;
        Ok(Some(InputReader {
            device,
            path: info.path().to_string_lossy().into_owned(),
        }))
    }

    /// Open the device with this vendor and product id whose top-level
    /// collection is `usage` (page, usage), preferring USB interface
    /// `interface`; `Ok(None)` when there is none. On macOS it is opened
    /// shared, not seized: macOS lets only root seize a keyboard
    /// (`kIOReturnNotPrivileged`), so the caller keeps its keys from the
    /// desktop by other means.
    pub fn open_interface(
        vendor: u16,
        product: u16,
        interface: i32,
        usage: (u16, u16),
    ) -> Result<Option<InputReader>, FeatureError> {
        let api = HidApi::new().map_err(|e| FeatureError::Failed(e.to_string()))?;
        let ours: Vec<_> = api
            .device_list()
            .filter(|d| d.vendor_id() == vendor && d.product_id() == product)
            .collect();
        let Some(info) = pick(&entries(&ours), interface, usage).map(|i| ours[i]) else {
            return Ok(None);
        };
        // hidapi's exclusive flag is process-wide: shared for this open only.
        #[cfg(target_os = "macos")]
        api.set_open_exclusive(false);
        let opened = api.open_path(info.path());
        #[cfg(target_os = "macos")]
        api.set_open_exclusive(true);
        let device = opened.map_err(|e| open_error(info, e))?;
        Ok(Some(InputReader {
            device,
            path: info.path().to_string_lossy().into_owned(),
        }))
    }

    /// hidapi path of the device (`/dev/hidrawN` on Linux).
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Where the device is plugged in (IOKit's `LocationID`), if known.
    #[cfg(target_os = "macos")]
    pub fn location_id(&self) -> Option<u32> {
        self.device.get_location_id().ok()
    }

    /// One input report into `buf` within `timeout_ms` (-1: wait); 0 when
    /// none came. An error means the device went away.
    pub fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, String> {
        self.device
            .read_timeout(buf, timeout_ms)
            .map_err(|e| e.to_string())
    }
}

/// Frames that match no pending request go to this callback (vendor key events, notices, late replies).
pub type FrameSink = Box<dyn FnMut(&Plaintext) + Send>;

/// An open vendor channel.
pub struct Transport {
    device: hidapi::HidDevice,
    id: DeviceId,
    sink: Option<FrameSink>,
    heartbeats_sent: u64,
}

impl fmt::Debug for Transport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Transport")
            .field("id", &self.id)
            .field("heartbeats_sent", &self.heartbeats_sent)
            .finish_non_exhaustive()
    }
}

impl Transport {
    /// Open the first vendor channel found.
    pub fn open_first(api: &HidApi) -> Result<Transport, Error> {
        let id = enumerate(api).into_iter().next().ok_or(Error::NoDevice)?;
        Transport::open(api, &id)
    }

    /// Open the given interface.
    pub fn open(api: &HidApi, id: &DeviceId) -> Result<Transport, Error> {
        let device = api.open_path(&id.path)?;
        device.set_blocking_mode(false)?;
        Ok(Transport {
            device,
            id: id.clone(),
            sink: None,
            heartbeats_sent: 0,
        })
    }

    /// Interface information.
    pub fn id(&self) -> &DeviceId {
        &self.id
    }

    /// Number of heartbeats sent.
    pub fn heartbeats_sent(&self) -> u64 {
        self.heartbeats_sent
    }

    /// Set the callback that receives unmatched frames.
    pub fn set_sink(&mut self, sink: Option<FrameSink>) {
        self.sink = sink;
    }

    /// Send one request plaintext (at most 64 bytes).
    pub fn send(&mut self, request: &[u8]) -> Result<(), Error> {
        let wire = frame::encode_request(request)?;
        let written = self.device.write(&wire)?;
        if written != wire.len() {
            return Err(Error::Hid(hidapi::HidError::IncompleteSendError {
                sent: written,
                all: wire.len(),
            }));
        }
        Ok(())
    }

    /// Read and decrypt one frame; `None` if nothing arrives within `timeout`.
    pub fn recv(&mut self, timeout: Duration) -> Result<Option<Plaintext>, Error> {
        let mut buf = [0u8; 64];
        let millis = timeout.as_millis().min(i32::MAX as u128) as i32;
        let n = self.device.read_timeout(&mut buf, millis)?;
        if n == 0 {
            return Ok(None);
        }
        match frame::decode_report(&buf[..n]) {
            Ok(plaintext) => Ok(Some(plaintext)),
            Err(e) => Err(Error::Protocol(e)),
        }
    }

    /// Pass every frame received within `timeout` to the sink; used for monitoring.
    pub fn pump(&mut self, timeout: Duration) -> Result<usize, Error> {
        let deadline = Instant::now() + timeout;
        let mut count = 0;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(count);
            }
            match self.recv(remaining)? {
                Some(plaintext) => {
                    count += 1;
                    if let Some(sink) = self.sink.as_mut() {
                        sink(&plaintext);
                    }
                }
                None => return Ok(count),
            }
        }
    }

    /// Send a request and wait for the first reply that satisfies `is_match`; other frames go to the sink.
    pub fn transact(
        &mut self,
        request: &[u8],
        timeout: Duration,
        mut is_match: impl FnMut(&Plaintext) -> bool,
    ) -> Result<Plaintext, Error> {
        self.send(request)?;
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::Timeout);
            }
            match self.recv(remaining)? {
                Some(plaintext) if is_match(&plaintext) => return Ok(plaintext),
                Some(plaintext) => {
                    if let Some(sink) = self.sink.as_mut() {
                        sink(&plaintext);
                    }
                }
                None => return Err(Error::Timeout),
            }
        }
    }

    /// Send one Studio heartbeat. There is no verified reply convention, so no reply is awaited.
    pub fn heartbeat(&mut self) -> Result<(), Error> {
        self.send(&status::HEARTBEAT)?;
        self.heartbeats_sent += 1;
        Ok(())
    }

    /// Host takeover (`true`) or handback (`false`). Sends only, does not wait.
    pub fn set_software_online(&mut self, online: bool) -> Result<(), Error> {
        self.send(&status::software_online(online))
    }

    /// Ask whether the unit is online. The receiver always answers; the status byte is what counts.
    pub fn query_online(&mut self, timeout: Duration) -> Result<bool, Error> {
        let reply = self.transact(&status::ONLINE_REQUEST, timeout, |f| {
            status::is_online_reply(f)
        })?;
        Ok(status::parse_online(&reply)?)
    }

    /// Query the battery. No reply while the unit is off.
    pub fn query_battery(&mut self, timeout: Duration) -> Result<Battery, Error> {
        let reply = self.transact(&status::BATTERY_REQUEST, timeout, |f| {
            status::is_battery_reply(f)
        })?;
        Ok(status::parse_battery(&reply)?)
    }

    /// Read one control's key binding.
    pub fn read_key(&mut self, index: u8, timeout: Duration) -> Result<KeyConfigReply, Error> {
        let request = keyconfig::read_request(index)?;
        let reply = self.transact(&request, timeout, |f| {
            keyconfig::matches(f, keyconfig::ACCESS_READ_REPLY, index)
        })?;
        Ok(keyconfig::parse_read_reply(&reply)?)
    }

    /// Write one control's key binding: wait for the write acknowledgement, then read back and compare; a mismatch is a failure.
    pub fn write_key(
        &mut self,
        index: u8,
        entries: &[KeyEntry],
        timeout: Duration,
    ) -> Result<KeyConfigReply, Error> {
        let request = keyconfig::write_request(index, entries)?;
        self.transact(&request, timeout, |f| keyconfig::is_write_ack(f, index))?;
        let readback = self.read_key(index, timeout)?;
        if readback.entries != entries {
            return Err(Error::ReadbackMismatch {
                expected: entries.to_vec(),
                actual: readback.entries,
            });
        }
        Ok(readback)
    }
}

/// Read-only watch of the receiver's standard HID interface (interface 2), used to notice device activity after handing control back.
///
/// Any report read (keyboard, mouse, media) means the user touched the device; contents are not parsed and nothing is sent.
pub struct InputWatch {
    device: hidapi::HidDevice,
    path: String,
}

impl fmt::Debug for InputWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InputWatch")
    }
}

impl InputWatch {
    /// Open interface 2 of the same receiver (same serial number) as the given vendor channel.
    pub fn open(api: &HidApi, vendor: &DeviceId) -> Result<InputWatch, Error> {
        let info = api
            .device_list()
            .find(|d| {
                d.vendor_id() == agentally_proto::VENDOR_ID
                    && d.product_id() == agentally_proto::PRODUCT_ID
                    && d.interface_number() == 2
                    && d.serial_number().map(str::to_owned) == vendor.serial
            })
            .ok_or(Error::NoDevice)?;
        let device = api.open_path(info.path())?;
        device.set_blocking_mode(false)?;
        let path = info.path().to_string_lossy().into_owned();
        Ok(InputWatch { device, path })
    }

    /// hidapi path of interface 2 (`/dev/hidrawN` on Linux).
    pub fn path(&self) -> &str {
        &self.path
    }

    /// All reports waiting now (report id first); empty if none.
    pub fn read_reports(&mut self) -> Result<Vec<Vec<u8>>, Error> {
        let mut out = Vec::new();
        let mut buf = [0u8; 64];
        while out.len() < 64 {
            let n = self.device.read_timeout(&mut buf, 0)?;
            if n == 0 {
                break;
            }
            out.push(buf[..n].to_vec());
        }
        Ok(out)
    }

    /// Whether any input report arrived within `timeout`; reports read are discarded.
    pub fn saw_activity(&mut self, timeout: Duration) -> Result<bool, Error> {
        let mut buf = [0u8; 64];
        let millis = timeout.as_millis().min(i32::MAX as u128) as i32;
        let n = self.device.read_timeout(&mut buf, millis)?;
        if n == 0 {
            return Ok(false);
        }
        // Drain the rest of the same batch so one action does not trigger several resumes.
        while self.device.read_timeout(&mut buf, 0)? > 0 {}
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYBOARD: (u16, u16) = (0x01, 0x06);

    #[test]
    fn pick_needs_the_keyboard_collection() {
        // A Jieli speaker or microphone with the same generic ids: no
        // keyboard, so no PicoKey.
        assert_eq!(pick(&[(3, 0x0C, 0x01)], 3, KEYBOARD), None);
        assert_eq!(pick(&[], 3, KEYBOARD), None);
    }

    #[test]
    fn pick_finds_the_keyboard_on_each_system() {
        // Linux (hidraw): one entry per interface, its first collection.
        assert_eq!(
            pick(&[(2, 0xFF00, 0x01), (3, 0x01, 0x06)], 3, KEYBOARD),
            Some(1)
        );
        // macOS: one entry per top-level collection.
        assert_eq!(
            pick(
                &[
                    (2, 0xFF00, 0x01),
                    (3, 0x01, 0x02),
                    (3, 0x01, 0x06),
                    (3, 0x0C, 0x01)
                ],
                3,
                KEYBOARD
            ),
            Some(2)
        );
        // No interface numbers reported: the keyboard collection decides.
        assert_eq!(pick(&[(-1, 0x01, 0x06)], 3, KEYBOARD), Some(0));
        // A keyboard on another interface only when none is on ours.
        assert_eq!(
            pick(&[(1, 0x01, 0x06), (3, 0x01, 0x06)], 3, KEYBOARD),
            Some(1)
        );
    }
}
