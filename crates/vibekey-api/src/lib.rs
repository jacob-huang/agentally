//! Local socket protocol between `vibekeyd` and its clients.
//!
//! Transport: a Unix stream socket, one JSON object per line in each direction.
//! A client sends [`Request`] lines; the daemon answers each with one
//! [`Message`]. After `subscribe` the connection becomes a one-way stream of
//! `Message::Event` lines until the client disconnects.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Bumped on incompatible changes to the line format.
pub const PROTOCOL_VERSION: u32 = 1;

/// Socket path: `$VIBEKEY_SOCKET`, else `$XDG_RUNTIME_DIR/vibekey/vibekeyd.sock`,
/// else `<temp dir>/vibekey-<user>/vibekeyd.sock`.
pub fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("VIBEKEY_SOCKET") {
        return p.into();
    }
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        return PathBuf::from(dir).join("vibekey").join("vibekeyd.sock");
    }
    let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
    std::env::temp_dir()
        .join(format!("vibekey-{user}"))
        .join("vibekeyd.sock")
}

/// Client → daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Ping,
    Status,
    Subscribe,
}

/// Daemon → client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Pong { protocol: u32, daemon: String },
    Status { status: Status },
    Subscribed,
    /// `t_ms`: Unix time in milliseconds when the daemon saw the event.
    Event { t_ms: u64, event: Event },
    Error { message: String },
}

/// A physical control that has press and release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    /// Top key (voice key on the factory layout).
    Key1,
    /// Middle key.
    Key2,
    /// Bottom key.
    Key3,
    /// Knob press.
    Knob,
}

/// Who is handling the controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Heartbeat running: controls arrive as vendor events, nothing is typed.
    Vendor,
    /// Control handed back (idle or daemon stopping): the firmware types its
    /// stored key table.
    Native,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Battery {
    pub millivolts: u16,
    pub percent: Option<u8>,
    pub charging: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// Key or knob press / release.
    Button { button: Button, pressed: bool },
    /// Knob rotation: +1 per step clockwise, -1 counter-clockwise.
    Knob { delta: i32 },
    /// Battery level or charging state changed.
    Battery { battery: Battery },
    /// Connection, key-unit presence or mode changed.
    Device {
        connected: bool,
        key_unit_online: Option<bool>,
        mode: Option<Mode>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub daemon: String,
    /// Receiver (USB dongle) is present and open.
    pub connected: bool,
    pub serial: Option<String>,
    pub receiver_firmware: Option<String>,
    pub key_unit_firmware: Option<String>,
    /// Key unit reachable over the radio link (receiver's status byte).
    pub key_unit_online: Option<bool>,
    pub mode: Option<Mode>,
    pub battery: Option<Battery>,
    pub heartbeats_sent: u64,
    /// Milliseconds since the receiver last echoed a heartbeat.
    pub last_echo_ms_ago: Option<u64>,
    /// Milliseconds since the last button or knob event.
    pub last_input_ms_ago: Option<u64>,
    pub subscribers: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_format_is_stable() {
        let r: Request = serde_json::from_str(r#"{"cmd":"subscribe"}"#).unwrap();
        assert_eq!(r, Request::Subscribe);
        let m = Message::Event {
            t_ms: 1,
            event: Event::Button {
                button: Button::Key1,
                pressed: true,
            },
        };
        assert_eq!(
            serde_json::to_string(&m).unwrap(),
            r#"{"type":"event","t_ms":1,"event":{"kind":"button","button":"key1","pressed":true}}"#
        );
        let k = Event::Knob { delta: -1 };
        assert_eq!(
            serde_json::to_string(&k).unwrap(),
            r#"{"kind":"knob","delta":-1}"#
        );
    }
}
