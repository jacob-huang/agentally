//! Replays real captures from `fixtures/` through the codec and the engine.

use std::time::{Duration, Instant};

use agentally_api::{Button, Event};
use agentally_proto::frame;
use agentallyd::engine::{Action, Config, Engine};

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn records(name: &str) -> Vec<serde_json::Value> {
    let path = format!("{}/../../fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn heartbeat_capture_decodes_identically_and_yields_expected_events() {
    let t0 = Instant::now();
    let mut engine = Engine::new(
        Config {
            idle_handoff: None,
            ..Config::default()
        },
        t0,
        None,
    );
    engine.on_connect(t0);
    let mut events = vec![];
    let mut frames = 0;
    for r in records("2026-12-08-passB-heartbeat.jsonl") {
        if r["kind"] != "if3" {
            continue;
        }
        let raw = unhex(r["raw"].as_str().unwrap());
        let plain = frame::decode_report(&raw).expect("decodes");
        // Rust codec must agree with tools/au05cap.py byte for byte.
        assert_eq!(plain.to_vec(), unhex(r["plain"].as_str().unwrap()));
        frames += 1;
        let t = t0 + Duration::from_secs_f64(r["t"].as_f64().unwrap());
        for a in engine.on_frame(&plain, t) {
            if let Action::Emit(e @ (Event::Button { .. } | Event::Knob { .. })) = a {
                events.push(e);
            }
        }
    }
    assert!(frames > 50, "only {frames} frames");
    let b = |button, pressed| Event::Button { button, pressed };
    let k = |delta| Event::Knob { delta };
    let expected = vec![
        // passB sweep
        b(Button::Key1, true),
        b(Button::Key1, false),
        b(Button::Key2, true),
        b(Button::Key2, false),
        b(Button::Key3, true),
        b(Button::Key3, false),
        k(1),
        k(1),
        k(1),
        k(-1),
        k(-1),
        k(-1),
        b(Button::Key1, true),
        b(Button::Key1, false),
        // passB-knob
        b(Button::Knob, true),
        b(Button::Knob, false),
    ];
    assert_eq!(events, expected);
}

#[test]
fn native_capture_has_no_vendor_key_events() {
    let t0 = Instant::now();
    let mut engine = Engine::new(Config::default(), t0, None);
    engine.on_connect(t0);
    for r in records("2026-12-08-passA-no-heartbeat.jsonl") {
        if r["kind"] != "if3" {
            continue;
        }
        let plain = frame::decode_report(&unhex(r["raw"].as_str().unwrap())).unwrap();
        for a in engine.on_frame(&plain, t0) {
            assert!(!matches!(
                a,
                Action::Emit(Event::Button { .. } | Event::Knob { .. })
            ));
        }
    }
}
