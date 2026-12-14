//! `agentally press-test`, for `agentally setup`: one press on the keypad
//! proves the whole way in (keypad, radio link, receiver, agentallyd), which
//! no status field does. Exit status: 0 a press came, 1 none came in time,
//! 2 skipped (Enter, or no receiver here).

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use agentally_api::{Event, Message, Request};

enum Seen {
    Press(String),
    Skip,
    Closed,
}

pub fn run(path: &PathBuf, timeout: u64) -> Result<u8, String> {
    let status = match crate::simple(path, &Request::Status)? {
        Message::Status { status } => status,
        other => return Err(format!("unexpected reply {other:?}")),
    };
    if !status.connected {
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
    if status.key_unit_online == Some(false) {
        println!("The keypad does not answer yet: turn it on (the switch on its side).");
    }
    println!(
        "Tap the keypad's top key (a tap does nothing by default), or press Enter here \
         to skip."
    );
    let (tx, rx) = mpsc::channel();
    let events = tx.clone();
    std::thread::spawn(move || loop {
        let mut line = String::new();
        if r.read_line(&mut line).unwrap_or(0) == 0 {
            let _ = events.send(Seen::Closed);
            return;
        }
        let press = match serde_json::from_str(line.trim_end()) {
            Ok(Message::Event {
                event:
                    Event::Button {
                        button,
                        pressed: true,
                    },
                ..
            }) => Some(
                match button {
                    agentally_api::Button::Key1 => "the top key",
                    agentally_api::Button::Key2 => "the middle key",
                    agentally_api::Button::Key3 => "the bottom key",
                    agentally_api::Button::Knob => "the knob",
                }
                .to_owned(),
            ),
            Ok(Message::Event {
                event: Event::Knob { .. },
                ..
            }) => Some("a knob turn".to_owned()),
            _ => None,
        };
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
            println!("Got {what}: the keypad, its radio link and the receiver work.");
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
