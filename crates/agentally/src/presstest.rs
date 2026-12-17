//! `agentally press-test`, for `agentally setup`: one press on the keypad
//! proves the whole way in (keypad, radio link, receiver, agentallyd), which
//! no status field does. Exit status: 0 a press came, 1 none came in time,
//! 2 skipped (Enter, or no receiver here).

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use agentally_api::{Event, Message, Request};

/// How often [`wait_for`] looks whether it should stop.
const STOP_POLL: Duration = Duration::from_millis(250);

enum Seen {
    Press(String),
    Skip,
    Closed,
}

/// What a message says was pressed, in words, or None if it is no press.
/// Control events name the control by its label; `button` and `knob` are
/// what an older agentallyd sends for the AU05.
fn press_label(m: &Message) -> Option<String> {
    let Message::Event { event, .. } = m else {
        return None;
    };
    match event {
        Event::Control {
            device,
            control,
            pressed: true,
        } => Some(
            agentally_api::devices::find(device)
                .and_then(|d| d.control(control))
                .map_or_else(|| control.clone(), |c| c.label.to_owned()),
        ),
        Event::ControlTurn {
            device, control, ..
        } => Some(
            match agentally_api::devices::find(device).and_then(|d| d.control(control)) {
                Some(c) if device == agentally_api::devices::AU05.id => {
                    format!("a {} turn", c.label.trim_start_matches("the "))
                }
                Some(c) => format!("{} turning", c.label),
                None => format!("{control} turning"),
            },
        ),
        Event::Button {
            button,
            pressed: true,
        } => Some(
            match button {
                agentally_api::Button::Key1 => "the top key",
                agentally_api::Button::Key2 => "the middle key",
                agentally_api::Button::Key3 => "the bottom key",
                agentally_api::Button::Knob => "the knob",
            }
            .to_owned(),
        ),
        Event::Knob { .. } => Some("a knob turn".to_owned()),
        _ => None,
    }
}

/// A press on `device`, by its label: only its `control` presses count (an
/// older agentallyd's AU05 events name no device).
fn device_press(m: &Message, device: &str) -> Option<String> {
    match m {
        Message::Event {
            event: Event::Control { device: d, .. },
            ..
        } if d == device => press_label(m),
        _ => None,
    }
}

/// For `agentally device setup`: wait for one press on `device`, its
/// `control` events only, until `stop` is set. Prints nothing; 0 a press
/// came, 1 none in time or stopped (`run`'s codes; nothing here skips, so
/// never 2).
pub fn wait_for(
    path: &PathBuf,
    device: &str,
    timeout: u64,
    stop: &AtomicBool,
) -> Result<u8, String> {
    let (s, mut r) = crate::connect(path, &Request::Subscribe)?;
    match crate::read_msg(&mut r)?.1 {
        Message::Subscribed { .. } => {}
        other => return Err(format!("unexpected reply {other:?}")),
    }
    let deadline = Instant::now() + Duration::from_secs(timeout);
    // Kept across timeouts: a read cut short keeps what it read of a line.
    let mut line = String::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || stop.load(Ordering::Relaxed) {
            return Ok(1);
        }
        s.set_read_timeout(Some(left.min(STOP_POLL)))
            .map_err(|e| e.to_string())?;
        match r.read_line(&mut line) {
            Ok(0) => return Err("agentallyd closed the connection".into()),
            Ok(_) => {
                let press = serde_json::from_str(line.trim_end())
                    .ok()
                    .and_then(|m| device_press(&m, device));
                if press.is_some() {
                    return Ok(0);
                }
                line.clear();
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
}

pub fn run(path: &PathBuf, timeout: u64) -> Result<u8, String> {
    let status = match crate::simple(path, &Request::Status)? {
        Message::Status { status } => status,
        other => return Err(format!("unexpected reply {other:?}")),
    };
    // The AU05, or an agentallyd that only knows it.
    let other = status
        .device
        .as_ref()
        .filter(|d| d.id != agentally_api::devices::AU05.id);
    let present = match other {
        Some(d) => status.devices.iter().any(|k| k.id == d.id && k.present),
        None => status.connected,
    };
    if !present {
        if let Some(d) = other {
            println!(
                "The {} is not connected: skipped. Run `agentally setup` again once it is.",
                d.name
            );
            return Ok(2);
        }
        println!(
            "The receiver is not on this computer (unplugged, or switched to another one): \
             skipped. Run `agentally setup` again once it is here to test the keypad."
        );
        return Ok(2);
    }
    let (_s, mut r) = crate::connect(path, &Request::Subscribe)?;
    match crate::read_msg(&mut r)?.1 {
        Message::Subscribed { .. } => {}
        other => return Err(format!("unexpected reply {other:?}")),
    }
    if other.is_none() && status.key_unit_online == Some(false) {
        println!("The keypad does not answer yet: turn it on (the switch on its side).");
    }
    match other {
        None => println!(
            "Tap the keypad's top key (a tap does nothing by default), or press Enter here \
             to skip."
        ),
        Some(d) => println!(
            "Press any button on the {}, or press Enter here to skip.",
            d.name
        ),
    }
    let works = match other {
        None => "the keypad, its radio link and the receiver work.".to_owned(),
        Some(d) => format!("the {} works.", d.name),
    };
    let (tx, rx) = mpsc::channel();
    let events = tx.clone();
    std::thread::spawn(move || loop {
        let mut line = String::new();
        if r.read_line(&mut line).unwrap_or(0) == 0 {
            let _ = events.send(Seen::Closed);
            return;
        }
        let press = serde_json::from_str(line.trim_end())
            .ok()
            .and_then(|m| press_label(&m));
        if let Some(p) = press {
            let _ = events.send(Seen::Press(p));
            return;
        }
    });
    // The terminal, not stdin: the installer runs setup with the script
    // on stdin.
    if let Ok(tty) = std::fs::File::open("/dev/tty") {
        std::thread::spawn(move || {
            let mut line = String::new();
            if BufReader::new(tty).read_line(&mut line).is_ok() {
                let _ = tx.send(Seen::Skip);
            }
        });
    }
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let left = || deadline.saturating_duration_since(Instant::now());
    match rx.recv_timeout(left()) {
        Ok(Seen::Press(what)) => {
            println!("Got {what}: {works}");
            Ok(0)
        }
        Ok(Seen::Skip) => {
            println!("skipped");
            Ok(2)
        }
        Ok(Seen::Closed) => Err("agentallyd closed the connection".into()),
        Err(_) => {
            println!(
                "No press within {timeout} s. Is the keypad on, and within a few metres \
                 of the receiver?"
            );
            Ok(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentally_api::Button;

    fn event(event: Event) -> Message {
        Message::Event { event, t_ms: 0 }
    }

    fn control(device: &str, control: &str) -> Message {
        event(Event::Control {
            device: device.into(),
            control: control.into(),
            pressed: true,
        })
    }

    #[test]
    fn a_stopped_wait_ends_without_a_press() {
        use std::io::Write;
        use std::sync::atomic::{AtomicBool, Ordering};
        let path = std::env::temp_dir().join(format!("agentally-wait-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.write_all(b"{\"type\":\"subscribed\",\"api\":1}\n")
                .unwrap();
            // Holds the connection open, sending nothing, until the client
            // hangs up.
            let _ = std::io::Read::read_to_end(&mut s, &mut Vec::new());
        });
        let stop = AtomicBool::new(false);
        let started = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                stop.store(true, Ordering::Relaxed);
            });
            assert_eq!(wait_for(&path, "siri_remote", 30, &stop), Ok(1));
        });
        assert!(started.elapsed() < Duration::from_secs(2));
        let _ = std::fs::remove_file(&path);
        server.join().unwrap();
    }

    #[test]
    fn wait_for_counts_only_that_device() {
        assert_eq!(device_press(&control("au05", "key1"), "siri_remote"), None);
        assert_eq!(
            device_press(&control("siri_remote", "select"), "siri_remote").as_deref(),
            Some("Select")
        );
        assert_eq!(
            device_press(&control("au05", "key1"), "au05").as_deref(),
            Some("the top key")
        );
        // Releases, turns and the old AU05 events are not that device's presses.
        assert_eq!(
            device_press(
                &event(Event::Control {
                    device: "siri_remote".into(),
                    control: "select".into(),
                    pressed: false,
                }),
                "siri_remote"
            ),
            None
        );
        assert_eq!(
            device_press(
                &event(Event::Button {
                    button: Button::Key1,
                    pressed: true
                }),
                "siri_remote"
            ),
            None
        );
        assert_eq!(
            device_press(&event(Event::Knob { delta: 1 }), "siri_remote"),
            None
        );
    }

    #[test]
    fn press_test_names_controls_by_label() {
        assert_eq!(
            press_label(&control("au05", "key1")).as_deref(),
            Some("the top key")
        );
        assert_eq!(
            press_label(&control("au05", "knob")).as_deref(),
            Some("the knob")
        );
        assert_eq!(
            press_label(&control("siri_remote", "select")).as_deref(),
            Some("Select")
        );
        // Releases are not presses.
        assert_eq!(
            press_label(&event(Event::Control {
                device: "au05".into(),
                control: "key1".into(),
                pressed: false,
            })),
            None
        );
        // An older agentallyd's AU05 events word the same.
        assert_eq!(
            press_label(&event(Event::Button {
                button: Button::Key3,
                pressed: true
            }))
            .as_deref(),
            Some("the bottom key")
        );
        assert_eq!(
            press_label(&event(Event::Knob { delta: 1 })).as_deref(),
            Some("a knob turn")
        );
        assert_eq!(
            press_label(&event(Event::ControlTurn {
                device: "au05".into(),
                control: "knob".into(),
                delta: 1
            }))
            .as_deref(),
            Some("a knob turn")
        );
    }
}
