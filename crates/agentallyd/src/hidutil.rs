//! `hidutil` key mappings, which keep a device's keys from macOS while
//! agentally drives it (the Siri Remote, the PicoKey on macOS). A
//! `UserKeyMapping` on a device's services maps each of its keys to a usage
//! nothing acts on; agentally still reads the raw reports. The mapping lives
//! on the services, so it goes when the device is unplugged.

/// A usage nothing acts on.
pub const UNUSED: u64 = 0xFF00000001;

/// The `UserKeyMapping` property that maps each of `sources` (usage page
/// << 32 | usage) to [`UNUSED`] while `active`, and nothing otherwise.
pub fn key_mapping_json(sources: &[u64], active: bool) -> String {
    let entries: Vec<String> = if active { sources } else { &[] }
        .iter()
        .map(|src| {
            format!(
                r#"{{"HIDKeyboardModifierMappingSrc":{src},"HIDKeyboardModifierMappingDst":{UNUSED}}}"#
            )
        })
        .collect();
    format!(r#"{{"UserKeyMapping":[{}]}}"#, entries.join(","))
}

/// Clears the key mappings agentally sets (the PicoKey's, the Siri
/// Remote's). Run at start: a daemon that crashed while one was active left
/// that device's keys silenced, and the driver sets the mapping again when
/// it opens the device. Clearing on an absent device does nothing. Returns
/// the failures, to log.
#[cfg(target_os = "macos")]
pub fn clear_leftovers(run: fn(&[&str]) -> Result<(), String>) -> Vec<String> {
    let off = key_mapping_json(&[], false);
    crate::picokey::MATCHING
        .into_iter()
        .chain([crate::siri_remote::MATCHING])
        .filter_map(|matching| {
            run(&["property", "--matching", matching, "--set", &off])
                .err()
                .map(|e| format!("cannot clear a key mapping left from before (hidutil: {e})"))
        })
        .collect()
}

#[cfg(target_os = "macos")]
const HIDUTIL: &str = "/usr/bin/hidutil";

/// Runs `/usr/bin/hidutil` with `args`.
#[cfg(target_os = "macos")]
pub fn run(args: &[&str]) -> Result<(), String> {
    let out = std::process::Command::new(HIDUTIL)
        .args(args)
        .output()
        .map_err(|e| format!("{HIDUTIL}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    Err(if said.is_empty() {
        format!("{HIDUTIL}: {}", out.status)
    } else {
        said
    })
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        static CALLS: RefCell<Vec<Vec<String>>> = const { RefCell::new(Vec::new()) };
    }

    fn record(args: &[&str]) -> Result<(), String> {
        CALLS.with(|c| {
            c.borrow_mut()
                .push(args.iter().map(|a| a.to_string()).collect())
        });
        Ok(())
    }

    fn clear(matching: &str) -> Vec<String> {
        [
            "property",
            "--matching",
            matching,
            "--set",
            r#"{"UserKeyMapping":[]}"#,
        ]
        .iter()
        .map(|a| a.to_string())
        .collect()
    }

    #[test]
    fn startup_clears_what_a_crash_left() {
        assert!(clear_leftovers(record).is_empty());
        let calls = CALLS.with(|c| c.borrow().clone());
        assert_eq!(
            calls,
            [
                clear(crate::picokey::MATCHING[0]),
                clear(crate::picokey::MATCHING[1]),
                clear(crate::siri_remote::MATCHING)
            ]
        );
    }

    #[test]
    fn startup_reports_a_failed_clear() {
        let errors = clear_leftovers(|_| Err("no".into()));
        assert_eq!(errors.len(), 3);
        assert_eq!(
            errors[0],
            "cannot clear a key mapping left from before (hidutil: no)"
        );
    }
}
