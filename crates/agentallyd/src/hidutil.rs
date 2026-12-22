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
