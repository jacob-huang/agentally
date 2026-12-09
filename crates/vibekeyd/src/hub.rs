//! Shared state between the device thread and socket clients: the latest
//! status snapshot and the list of event subscribers.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use vibekey_api::{Event, Message, Status};

use vibekey_config::{Config, DeliverMode};

use crate::sessions::Registry;

/// Lines buffered per subscriber before it is considered stuck and dropped.
const SUBSCRIBER_BACKLOG: usize = 256;

pub struct Hub {
    subscribers: Mutex<Vec<SyncSender<String>>>,
    status: Mutex<Status>,
    /// Agent sessions reported by hooks; read by the device thread.
    pub registry: Mutex<Registry>,
    /// Current config; replaced on reload by the device thread.
    config: Mutex<Arc<Config>>,
    /// Runtime delivery switch (CLI or `voice_deliver_toggle`); wins over
    /// `voice.deliver`, loses to a binding's own `deliver`.
    deliver_override: Mutex<Option<DeliverMode>>,
    /// `vibekey keys --refresh`: re-read the key table on the next loop.
    pub keys_refresh: std::sync::atomic::AtomicBool,
}

impl Hub {
    pub fn new(config: Config) -> Hub {
        Hub {
            subscribers: Mutex::default(),
            status: Mutex::default(),
            registry: Mutex::default(),
            config: Mutex::new(Arc::new(config)),
            deliver_override: Mutex::new(None),
            keys_refresh: Default::default(),
        }
    }

    /// Delivery for voice bindings without their own `deliver`.
    pub fn deliver_mode(&self) -> DeliverMode {
        self.deliver_override.lock().unwrap().unwrap_or(self.config().voice.deliver_mode)
    }

    /// Set (or with `None` clear) the runtime switch. Refuses a mode the
    /// config cannot carry out ("command" without a command).
    pub fn set_deliver(&self, mode: Option<DeliverMode>) -> Result<DeliverMode, String> {
        if let Some(m) = mode {
            self.config().voice.delivering(m)?;
        }
        *self.deliver_override.lock().unwrap() = mode;
        let now = self.deliver_mode();
        eprintln!(
            "voice: delivery {}{}",
            now.name(),
            if mode.is_some() { " (switched)" } else { " (from the config)" }
        );
        self.publish(Event::VoiceDeliver { mode: now.name().into() });
        Ok(now)
    }

    pub fn config(&self) -> Arc<Config> {
        self.config.lock().unwrap().clone()
    }

    pub fn set_config(&self, c: Config) {
        *self.config.lock().unwrap() = Arc::new(c);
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
        drop(r);
        s.voice_deliver = Some(self.deliver_mode().name().into());
        s.voice_deliver_switched = self.deliver_override.lock().unwrap().is_some();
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
