//! agentallyd's socket, one JSON object per line each way (docs/API.md):
//! one-off requests, and a thread that follows the events and sends a fresh
//! [`Snapshot`] whenever what the menu bar shows may change.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::Sender;
use std::time::Duration;

use agentally_api::{socket_path, Event, Message, Request};

use crate::view::Snapshot;

/// Read again this often even without events (times in the menu, and a
/// daemon that went away without closing the socket).
const REFRESH: Duration = Duration::from_secs(30);
/// Wait this long before connecting again after the daemon went away.
const RECONNECT: Duration = Duration::from_secs(5);

fn send(stream: &mut UnixStream, req: &Request) -> io::Result<()> {
    let mut line = serde_json::to_string(req).map_err(io::Error::other)?;
    line.push('\n');
    stream.write_all(line.as_bytes())
}

fn read(reader: &mut impl BufRead) -> io::Result<Message> {
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    serde_json::from_str(line.trim_end()).map_err(io::Error::other)
}

/// Send one request and read the reply.
pub fn request(req: &Request) -> io::Result<Message> {
    let mut stream = UnixStream::connect(socket_path())?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    send(&mut stream, req)?;
    read(&mut BufReader::new(stream))
}

/// Status and sessions; `running: false` if the daemon does not answer.
pub fn snapshot() -> Snapshot {
    let status = match request(&Request::Status) {
        Ok(Message::Status { status }) => status,
        _ => return offline(),
    };
    let sessions = match request(&Request::Sessions) {
        Ok(Message::Sessions { sessions }) => sessions,
        _ => return offline(),
    };
    Snapshot {
        running: true,
        status: Some(status),
        sessions,
        ..offline()
    }
}

/// No daemon: still the coding agents, for "Configure with …".
pub fn offline() -> Snapshot {
    Snapshot {
        coding: agentally_api::agents::installed()
            .into_iter()
            .map(|(a, _)| a)
            .collect(),
        chosen: agentally_api::agents::chosen(),
        ..Snapshot::default()
    }
}

/// Whether an event can change what the menu bar shows.
fn matters(e: &Event) -> bool {
    matches!(
        e,
        Event::Agent { .. }
            | Event::Sessions { .. }
            | Event::Device { .. }
            | Event::Battery { .. }
            | Event::Config { .. }
            | Event::VoiceDeliver { .. }
            | Event::ActiveDevice { .. }
    )
}

/// Follow the daemon for good: a snapshot on connect, on each event that
/// matters, every `REFRESH`, and an empty one when the daemon goes away.
/// Returns when the receiving side is gone.
pub fn watch(tx: Sender<Snapshot>) {
    loop {
        if subscribe(&tx).is_err() {
            return;
        }
        // The daemon went away, or is not running yet.
        if tx.send(offline()).is_err() {
            return;
        }
        std::thread::sleep(RECONNECT);
    }
}

/// One subscription, until the daemon goes away (`Ok`) or the receiving
/// side does (`Err`).
fn subscribe(tx: &Sender<Snapshot>) -> Result<(), ()> {
    let Ok(mut stream) = UnixStream::connect(socket_path()) else {
        return Ok(());
    };
    if send(&mut stream, &Request::Subscribe).is_err()
        || stream.set_read_timeout(Some(REFRESH)).is_err()
    {
        return Ok(());
    }
    let mut reader = BufReader::new(stream);
    loop {
        let fresh = match read(&mut reader) {
            Ok(Message::Subscribed { .. }) => true,
            Ok(Message::Event { event, .. }) => matters(&event),
            Ok(_) => false,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                true
            }
            // A line that is not a message we know (an event from a newer
            // agentallyd): read status again rather than drop the
            // subscription and show the daemon as gone.
            Err(e) if e.kind() == io::ErrorKind::Other => true,
            Err(_) => return Ok(()),
        };
        if fresh {
            tx.send(snapshot()).map_err(|_| ())?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentally_api::{AgentState, Battery};

    #[test]
    fn events_that_change_the_bar() {
        assert!(matters(&Event::Agent {
            state: AgentState::Done
        }));
        assert!(matters(&Event::Sessions { count: 2 }));
        assert!(matters(&Event::Battery {
            battery: Battery {
                millivolts: 4000,
                percent: Some(70),
                charging: None
            }
        }));
        assert!(matters(&Event::Config { error: None }));
        assert!(matters(&Event::ActiveDevice {
            device: Some("siri_remote".into())
        }));
        assert!(!matters(&Event::Knob { delta: 1 }));
    }
}
