//! Unix socket server speaking the `agentally-api` JSON-lines protocol.

use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::thread;

use std::time::Instant;

use agentally_api::{AgentState, Event, Message, Request, API_VERSION};
use agentally_config::HookOutcome;

use crate::hub::{now_ms, DeviceRequest, Hub};

/// Bind the socket, refusing if another daemon answers on it and replacing a
/// stale socket file otherwise. Directory 0700, socket 0600.
pub fn bind(path: &Path) -> io::Result<UnixListener> {
    if let Some(dir) = path.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    if path.exists() {
        if UnixStream::connect(path).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("another agentallyd is listening on {}", path.display()),
            ));
        }
        fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

pub fn serve(listener: UnixListener, hub: Arc<Hub>) {
    for conn in listener.incoming() {
        match conn {
            Ok(stream) => {
                let hub = hub.clone();
                thread::spawn(move || {
                    let _ = handle(stream, &hub);
                });
            }
            Err(e) => log!("socket accept failed: {e}"),
        }
    }
}

fn send(w: &mut impl Write, m: &Message) -> io::Result<()> {
    let mut line = serde_json::to_string(m).map_err(io::Error::other)?;
    line.push('\n');
    w.write_all(line.as_bytes())
}

/// Hand a fix-lights step to the device thread and wait for its frames.
fn repair(hub: &Hub, step: agentally_api::RepairStep) -> Message {
    let st = hub.status();
    if !st.connected || st.key_unit_online != Some(true) {
        return Message::Error {
            message: "the key unit is not reachable (receiver not connected or key unit offline)"
                .into(),
        };
    }
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let mut slot = hub.repair.lock().unwrap();
        if slot.is_some() {
            return Message::Error {
                message: "another repair step is running".into(),
            };
        }
        *slot = Some((step, tx));
    }
    match rx.recv_timeout(std::time::Duration::from_secs(30)) {
        Ok(Ok(frames)) => Message::Frames { frames },
        Ok(Err(message)) => Message::Error { message },
        Err(_) => {
            hub.repair.lock().unwrap().take();
            Message::Error {
                message: "the device thread did not run the step".into(),
            }
        }
    }
}

/// Hand an `agentally device` request to the device thread and wait for the
/// settings it read.
fn device_settings(hub: &Hub, change: Option<agentally_api::DeviceChange>) -> Message {
    if let Some(Err(message)) = change.map(|c| c.check()) {
        return Message::Error { message };
    }
    let st = hub.status();
    if !st.connected || st.key_unit_online != Some(true) {
        return Message::Error {
            message: "the key unit is not reachable (receiver not connected, or key unit off or asleep: press a key to wake it)"
                .into(),
        };
    }
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let mut slot = hub.device_settings.lock().unwrap();
        if slot.is_some() {
            return Message::Error {
                message: "another settings request is running".into(),
            };
        }
        *slot = Some((change, tx));
    }
    match rx.recv_timeout(std::time::Duration::from_secs(40)) {
        Ok(Ok((settings, changed))) => Message::DeviceSettings { settings, changed },
        Ok(Err(message)) => Message::Error { message },
        Err(_) => {
            hub.device_settings.lock().unwrap().take();
            Message::Error {
                message: "the device thread did not run the request".into(),
            }
        }
    }
}

/// Hand a `device.use` or `device.setup` request to the device thread and
/// wait for it to switch (or refuse).
fn device_request(hub: &Hub, request: DeviceRequest) -> Message {
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let mut slot = hub.device_request.lock().unwrap();
        if slot.is_some() {
            return Message::Error {
                message: "another device switch is running".into(),
            };
        }
        *slot = Some((request, tx));
    }
    match rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(Ok(())) => Message::Ok,
        Ok(Err(message)) => Message::Error { message },
        Err(_) => {
            hub.device_request.lock().unwrap().take();
            Message::Error {
                message: "the device thread did not run the request".into(),
            }
        }
    }
}

/// Show a session's Orca terminal, as the knob's `orca_next` does.
fn orca_show(hub: &Hub, handle: String) -> Message {
    let known = hub
        .registry
        .lock()
        .unwrap()
        .list(Instant::now())
        .iter()
        .any(|s| s.orca.as_deref() == Some(handle.as_str()));
    if !known {
        return Message::Error {
            message: format!("no current session in Orca terminal {handle}"),
        };
    }
    let Some(cli) = crate::orca::cli(hub) else {
        return Message::Error {
            message: "no Orca CLI known: set orca.cli".into(),
        };
    };
    log!("orca: showing {handle} (panel menu)");
    crate::orca::switch(cli, handle);
    Message::Ok
}

/// Record which process reported a session, once per session.
fn note_process(hub: &Hub, peer: Option<u32>, source: &str, id: &str) {
    let Some(pid) = peer else {
        return;
    };
    if !hub.registry.lock().unwrap().needs_process(source, id) {
        return;
    }
    let p = crate::procinfo::chain(pid);
    hub.registry.lock().unwrap().set_process(source, id, p);
}

fn handle(stream: UnixStream, hub: &Hub) -> io::Result<()> {
    let peer = crate::procinfo::peer_pid(&stream);
    let mut out = stream.try_clone()?;
    for line in BufReader::new(stream).lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Request>(&line) {
            Ok(Request::Ping) => Message::Pong {
                protocol: API_VERSION,
                api: API_VERSION,
                daemon: env!("CARGO_PKG_VERSION").into(),
            },
            Ok(Request::Status) => Message::Status {
                status: hub.status(),
            },
            Ok(Request::SessionUpdate {
                source,
                id,
                state,
                cwd,
                event,
            }) => {
                let why = event.unwrap_or_else(|| "manual".into());
                update_session(hub, &source, &id, state, cwd, &why);
                hub.registry.lock().unwrap().explain(
                    &source,
                    &id,
                    why.clone(),
                    if why == "manual" {
                        format!("{}, set by hand", state.name())
                    } else {
                        crate::sessions::reason(state, &why, None, None)
                    },
                );
                note_process(hub, peer, &source, &id);
                Message::Ok
            }
            Ok(Request::Hook {
                agent,
                event,
                session_id,
                cwd,
                detail,
                tool,
                orca,
            }) => {
                if hub.registry.lock().unwrap().heard_hook(&agent) {
                    log!("hooks: {agent} hooks report again");
                    hub.publish(agentally_api::Event::Sessions {
                        count: hub.registry.lock().unwrap().len(),
                    });
                }
                let why = match &detail {
                    Some(d) => format!("{event}:{d}"),
                    None => event.clone(),
                };
                match hub.config().hook(&agent, &event, detail.as_deref()) {
                    HookOutcome::State(_)
                        if hub.registry.lock().unwrap().ended_lately(
                            &agent,
                            &session_id,
                            Instant::now(),
                        ) =>
                    {
                        let short: String = session_id.chars().take(8).collect();
                        log!("session {agent}/{short}: {why} after its end, ignored");
                    }
                    HookOutcome::State(state) => {
                        update_session(hub, &agent, &session_id, state, cwd, &event);
                        hub.registry.lock().unwrap().explain(
                            &agent,
                            &session_id,
                            why,
                            crate::sessions::reason(
                                state,
                                &event,
                                detail.as_deref(),
                                tool.as_deref(),
                            ),
                        );
                        note_process(hub, peer, &agent, &session_id);
                        if let Some(o) = orca {
                            hub.registry
                                .lock()
                                .unwrap()
                                .set_orca(&agent, &session_id, o);
                        }
                    }
                    HookOutcome::End => {
                        if hub.registry.lock().unwrap().end(&agent, &session_id) {
                            let short: String = session_id.chars().take(8).collect();
                            log!("session {agent}/{short}: ended ({event})");
                        }
                    }
                    HookOutcome::Settle => {
                        let now = hub.registry.lock().unwrap().state(&agent, &session_id);
                        if now == Some(AgentState::Working) {
                            update_session(hub, &agent, &session_id, AgentState::Idle, cwd, &event);
                            hub.registry.lock().unwrap().explain(
                                &agent,
                                &session_id,
                                why,
                                "stopped working".into(),
                            );
                        }
                    }
                    HookOutcome::Ignore => {}
                }
                Message::Ok
            }
            Ok(Request::VoiceDeliver { mode }) => {
                let m = match mode.as_str() {
                    "default" => Ok(None),
                    m => agentally_config::DeliverMode::parse(m)
                        .map(Some)
                        .ok_or_else(|| {
                            format!("unknown delivery {m:?} (type, orca, command, default)")
                        }),
                };
                match m.and_then(|m| hub.set_deliver(m)) {
                    Ok(_) => Message::Ok,
                    Err(e) => Message::Error { message: e },
                }
            }
            Ok(Request::SessionEnd { source, id }) => {
                hub.registry.lock().unwrap().end(&source, &id);
                Message::Ok
            }
            Ok(Request::Focus { app, names }) => {
                hub.set_focus(&app, &names);
                Message::Ok
            }
            Ok(Request::KeysRefresh) => {
                hub.keys_refresh
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                Message::Ok
            }
            Ok(Request::LightsRepair { step }) => repair(hub, step),
            Ok(Request::DeviceSettings { set }) => device_settings(hub, set),
            Ok(Request::UseDevice { device }) => device_request(hub, DeviceRequest::Use(device)),
            Ok(Request::SetUpDevice { device }) => {
                device_request(hub, DeviceRequest::SetUp(device))
            }
            Ok(Request::RemoveDevice { device }) => {
                device_request(hub, DeviceRequest::Remove(device))
            }
            Ok(Request::OrcaShow { handle }) => orca_show(hub, handle),
            Ok(Request::Sessions) => Message::Sessions {
                sessions: hub.registry.lock().unwrap().list(Instant::now()),
            },
            Ok(Request::Subscribe) => {
                let rx = hub.subscribe();
                send(&mut out, &Message::Subscribed { api: API_VERSION })?;
                let st = hub.status();
                let mut snapshot = vec![Event::Device {
                    connected: st.connected,
                    key_unit_online: st.key_unit_online,
                    mode: st.mode,
                }];
                if let Some(battery) = st.battery {
                    snapshot.push(Event::Battery { battery });
                }
                for event in snapshot {
                    send(
                        &mut out,
                        &Message::Event {
                            t_ms: now_ms(),
                            event,
                        },
                    )?;
                }
                for event_line in rx {
                    out.write_all(event_line.as_bytes())?;
                    out.write_all(b"\n")?;
                }
                return Ok(());
            }
            Err(e) => Message::Error {
                message: format!("bad request: {e}"),
            },
        };
        send(&mut out, &reply)?;
    }
    Ok(())
}

fn update_session(
    hub: &Hub,
    source: &str,
    id: &str,
    state: AgentState,
    cwd: Option<String>,
    why: &str,
) {
    let prev = hub
        .registry
        .lock()
        .unwrap()
        .update(source, id, state, cwd, Instant::now());
    if prev != Some(state) {
        let short: String = id.chars().take(8).collect();
        log!(
            "session {source}/{short}: {} → {} ({why})",
            prev.map_or("new", |p| p.name()),
            state.name()
        );
    }
}
