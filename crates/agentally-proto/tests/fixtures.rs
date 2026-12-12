//! Decode every captured vendor frame in `fixtures/` (recorded from our unit,
//! firmware 4.6.3, on 2026-12-08) and check it against what the capture tools
//! decoded at the time, so a codec change that breaks real traffic fails here.

use std::path::PathBuf;

use agentally_proto::event::VendorKeyEvent;
use agentally_proto::{frame, settings, status};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

fn hex(s: &str) -> Vec<u8> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// The string value of `"key": "…"` in one JSON line (the capture files hold
/// flat objects with plain hex strings, so no JSON parser is needed).
fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let tag = format!("\"{key}\": \"");
    let start = line.find(&tag)? + tag.len();
    let len = line[start..].find('"')?;
    Some(&line[start..start + len])
}

/// Every vendor-channel frame (interface 3) in the capture files:
/// (file, raw wire bytes, plaintext the capture tool decoded, its description).
fn frames() -> Vec<(String, Vec<u8>, Vec<u8>, String)> {
    let mut out = Vec::new();
    let mut files: Vec<_> = std::fs::read_dir(fixtures())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    files.sort();
    for path in files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        for line in std::fs::read_to_string(&path).unwrap().lines() {
            if field(line, "kind") != Some("if3") {
                continue;
            }
            let (Some(raw), Some(plain)) = (field(line, "raw"), field(line, "plain")) else {
                continue;
            };
            out.push((
                name.clone(),
                hex(raw),
                hex(plain),
                field(line, "desc").unwrap_or("").to_owned(),
            ));
        }
    }
    out
}

#[test]
fn every_captured_frame_decrypts_to_the_recorded_plaintext() {
    let frames = frames();
    assert!(
        frames.len() > 700,
        "only {} frames found in {:?}",
        frames.len(),
        fixtures()
    );
    for (file, raw, plain, _) in &frames {
        let decoded = frame::decode_report(raw).unwrap_or_else(|e| panic!("{file}: {e:?}"));
        assert_eq!(&decoded[..], &plain[..], "{file}");
    }
}

#[test]
fn captured_key_events_decode_by_physical_index() {
    let mut presses = [0usize; 6];
    let mut releases = [0usize; 6];
    for (file, _, plain, _) in frames().iter().filter(|(f, ..)| f.contains("passB")) {
        if plain[0] & 0x1F != 0x0B || plain[1] != 0x10 {
            continue;
        }
        let e = VendorKeyEvent::decode(plain).unwrap_or_else(|| panic!("{file}: {plain:02x?}"));
        let i = plain[4] as usize;
        assert!(i < 6, "{file}: index {i}");
        if e.pressed {
            presses[i] += 1;
        } else {
            releases[i] += 1;
        }
    }
    // Pass B pressed every control while the heartbeat ran.
    assert!(
        presses.iter().all(|&n| n > 0),
        "presses per index {presses:?}"
    );
    // Keys and the knob press come with a release; knob turns (4, 5) do not.
    for i in 0..4 {
        assert_eq!(
            presses[i], releases[i],
            "index {i}: {presses:?} vs {releases:?}"
        );
    }
}

#[test]
fn captured_battery_notices_match_the_recorded_voltage() {
    let mut n = 0;
    for (file, _, plain, desc) in frames() {
        if !status::is_battery_notice(&plain) {
            continue;
        }
        let b = status::parse_battery_notice(&plain).unwrap_or_else(|e| panic!("{file}: {e:?}"));
        if let Some(mv) = desc
            .split("mV=")
            .nth(1)
            .and_then(|s| s.split_whitespace().next())
        {
            assert_eq!(b.millivolts.to_string(), mv, "{file}: {desc}");
        }
        assert!(
            (3300..=4300).contains(&b.millivolts),
            "{file}: {} mV",
            b.millivolts
        );
        n += 1;
    }
    assert!(n > 0);
}

#[test]
fn captured_lighting_replies_parse_with_four_lights() {
    let mut n = 0;
    for (file, _, plain, _) in frames() {
        if !settings::is_lighting_reply(&plain) {
            continue;
        }
        let l = settings::parse_lighting(&plain).unwrap_or_else(|e| panic!("{file}: {e:?}"));
        assert!(l.mode <= 2, "{file}: mode {}", l.mode);
        assert!(
            l.lights.iter().all(|x| x.kind <= 2),
            "{file}: {:?}",
            l.lights
        );
        n += 1;
    }
    assert!(n > 100, "{n} lighting replies");
}

#[test]
fn recorded_version_replies_read_4_6_3() {
    // From fixtures/2026-12-08-readonly-queries.txt.
    let receiver = hex("06 02 03 11 41 00 00 16 28 00 04 06 03 26 09 29 09 10");
    let key_unit = hex("81 04 04 11 41 00 00 28 28 01 04 06 03 26 09 29 09 10");
    let text = std::fs::read_to_string(fixtures().join("2026-12-08-readonly-queries.txt")).unwrap();
    assert!(text.contains("06 02 03 11 41 00 00 16 28 00 04 06 03"));
    assert!(text.contains("81 04 04 11 41 00 00 28 28 01 04 06 03"));
    assert_eq!(
        settings::parse_version(&receiver).unwrap().to_string(),
        "4.6.3"
    );
    assert_eq!(
        settings::parse_version(&key_unit).unwrap().to_string(),
        "4.6.3"
    );
}
