//! Shared state between the device thread and socket clients: the latest
//! status snapshot and the list of event subscribers.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use vibekey_api::{Event, Message, Status};

use crate::sessions::Registry;

/// Lines buffered per subscriber before it is considered stuck and dropped.
const SUBSCRIBER_BACKLOG: usize = 256;

#[derive(Default)]
pub struct Hub {
    subscribers: Mutex<Vec<SyncSender<String>>>,
    status: Mutex<Status>,
    /// Agent sessions reported by hooks; read by the device thread.
    pub registry: Mutex<Registry>,
}

impl Hub {
    pub fn new() -> Hub {
        Hub::default()
    }

    pub fn publish(&self, event: Event) {
        let line = match serde_json::to_string(&Message::Event { t_ms: now_ms(), event }) {
            Ok(l) => l,
            Err(_) => return,
        };
        let mut subs = self.subscribers.lock().unwrap();
        subs.retain(|tx| match tx.try_send(line.clone()) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                eprintln!("dropping a subscriber that stopped reading");
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        });
    }

    pub fn subscribe(&self) -> Receiver<String> {
        let (tx, rx) = sync_channel(SUBSCRIBER_BACKLOG);
        self.subscribers.lock().unwrap().push(tx);
        rx
    }

    pub fn set_status(&self, status: Status) {
        *self.status.lock().unwrap() = status;
    }

    pub fn status(&self) -> Status {
        let mut s = self.status.lock().unwrap().clone();
        s.subscribers = self.subscribers.lock().unwrap().len();
        // Sessions change between device-thread snapshots; read them live.
        let r = self.registry.lock().unwrap();
        s.agent_state = Some(r.aggregate());
        s.sessions = r.len();
        s
    }
}

/// Unix time in milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
