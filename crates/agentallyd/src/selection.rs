//! Which device is active: the remembered state file and the choice made
//! when the daemon starts. Pure apart from `load` and `save`.

use agentally_api::devices::{self, DeviceKind};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// `$XDG_STATE_HOME/agentally` (default `~/.local/state/agentally`).
pub fn state_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("agentally"))
}

/// What the user asked for: follow the devices, or one named device.
/// Serialised as `"auto"` or the device id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Choice {
    Auto,
    Device(String),
}

impl From<Choice> for String {
    fn from(c: Choice) -> String {
        match c {
            Choice::Auto => "auto".to_string(),
            Choice::Device(id) => id,
        }
    }
}

impl From<String> for Choice {
    fn from(s: String) -> Choice {
        if s == "auto" {
            Choice::Auto
        } else {
            Choice::Device(s)
        }
    }
}

/// The contents of `devices.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remembered {
    pub choice: Choice,
    /// Devices the user has set up.
    pub set_up: Vec<String>,
    /// Most recently active first.
    pub recent: Vec<String>,
}

impl Remembered {
    /// What an install from before multiple devices amounts to: the AU05 is
    /// set up and the most recent.
    pub fn upgrade_default() -> Remembered {
        Remembered {
            choice: Choice::Auto,
            set_up: vec![devices::AU05.id.to_string()],
            recent: vec![devices::AU05.id.to_string()],
        }
    }

    /// A missing, unreadable or corrupt file gives `upgrade_default()`;
    /// corruption (or a read error other than not-found) is logged.
    pub fn load(path: &Path) -> Remembered {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    log!("cannot read {}: {e}; using defaults", path.display());
                }
                return Remembered::upgrade_default();
            }
        };
        match serde_json::from_str(&text) {
            Ok(r) => r,
            Err(e) => {
                log!("{} is corrupt ({e}); using defaults", path.display());
                Remembered::upgrade_default()
            }
        }
    }

    /// Writes a temp file beside `path`, then renames it over.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, text)
            .and_then(|()| std::fs::rename(&tmp, path))
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Moves `id` to the front of `recent`, dropping any other copy.
    pub fn activated(&mut self, id: &str) {
        self.recent.retain(|r| r != id);
        self.recent.insert(0, id.to_string());
    }

    /// `id` is no longer set up: off `set_up` and `recent`, and a choice of
    /// it becomes automatic.
    pub fn forget(&mut self, id: &str) {
        self.set_up.retain(|s| s != id);
        self.recent.retain(|r| r != id);
        if self.choice == Choice::Device(id.to_string()) {
            self.choice = Choice::Auto;
        }
    }
}

/// The device to run when the daemon starts, or `None` if there is
/// nothing to run or wait for. Ids not in the catalog are ignored.
pub fn at_start(
    r: &Remembered,
    present: &dyn Fn(&str) -> bool,
    has_driver: &dyn Fn(&str) -> bool,
) -> Option<&'static DeviceKind> {
    if let Choice::Device(id) = &r.choice {
        return devices::find(id).filter(|d| has_driver(d.id));
    }
    let eligible = |id: &str| {
        devices::find(id).filter(|d| has_driver(d.id) && r.set_up.iter().any(|s| s == d.id))
    };
    let last = r.recent.iter().find_map(|id| eligible(id));
    if let Some(d) = last.filter(|d| present(d.id)) {
        return Some(d);
    }
    r.recent
        .iter()
        .filter_map(|id| eligible(id))
        .chain(
            devices::ALL
                .iter()
                .copied()
                .filter(|d| eligible(d.id).is_some()),
        )
        .find(|d| present(d.id))
        .or(last)
}

/// What `agentally device use <id>` asks for, if it can be done: `auto`, or
/// a known device that has a driver and has been set up.
pub fn check_use(
    id: &str,
    r: &Remembered,
    has_driver: &dyn Fn(&str) -> bool,
) -> Result<Choice, String> {
    if id == "auto" {
        return Ok(Choice::Auto);
    }
    let d = check_setup(id, has_driver)?;
    if !r.set_up.iter().any(|s| s == d.id) {
        return Err(format!(
            "the {} is not set up yet; run: agentally device setup {}",
            d.name, d.id
        ));
    }
    Ok(Choice::Device(d.id.to_string()))
}

/// What `agentally device setup <id>` asks for, if it can be done: a known
/// device that has a driver (set up or not).
pub fn check_setup(
    id: &str,
    has_driver: &dyn Fn(&str) -> bool,
) -> Result<&'static DeviceKind, String> {
    let d = devices::find(id).ok_or_else(|| devices::unknown_device(id))?;
    if !has_driver(d.id) {
        return Err(format!("the {} is not supported yet", d.name));
    }
    Ok(d)
}

/// What `agentally device remove <id>` asks for, if it can be done: a known
/// device with a driver that is set up. The AU05 may not go while no other
/// device is set up; the Siri Remote always may.
pub fn check_remove(
    id: &str,
    r: &Remembered,
    has_driver: &dyn Fn(&str) -> bool,
) -> Result<&'static DeviceKind, String> {
    let d = check_setup(id, has_driver)?;
    if !r.set_up.iter().any(|s| s == d.id) {
        return Err(format!("the {} is not set up", d.name));
    }
    let another = r
        .set_up
        .iter()
        .any(|s| s != d.id && devices::find(s).is_some_and(|k| has_driver(k.id)));
    if d.id == devices::AU05.id && !another {
        return Err("agentally needs a device that is set up; set up another one first.".into());
    }
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("agentally-sel-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("devices.json")
    }

    fn rem(choice: Choice, set_up: &[&str], recent: &[&str]) -> Remembered {
        Remembered {
            choice,
            set_up: set_up.iter().map(|s| s.to_string()).collect(),
            recent: recent.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn pick(r: &Remembered, present: &[&str], drivers: &[&str]) -> Option<&'static str> {
        at_start(r, &|id| present.contains(&id), &|id| drivers.contains(&id)).map(|d| d.id)
    }

    const BOTH: &[&str] = &["au05", "siri_remote"];

    #[test]
    fn missing_file_means_au05_set_up_and_most_recent() {
        let p = tmp("missing");
        let r = Remembered::load(&p);
        assert_eq!(r, rem(Choice::Auto, &["au05"], &["au05"]));
    }

    #[test]
    fn corrupt_file_means_the_upgrade_default() {
        let p = tmp("corrupt");
        for bad in [
            "not json",
            "[1,2]",
            r#"{"choice":5,"set_up":[],"recent":[]}"#,
            "",
        ] {
            std::fs::write(&p, bad).unwrap();
            assert_eq!(Remembered::load(&p), Remembered::upgrade_default(), "{bad}");
        }
    }

    #[test]
    fn explicit_choice_is_waited_for_when_absent() {
        let r = rem(
            Choice::Device("siri_remote".into()),
            &["au05", "siri_remote"],
            &["au05"],
        );
        assert_eq!(pick(&r, &["au05"], BOTH), Some("siri_remote"));
        // No driver for it: nothing.
        assert_eq!(pick(&r, &["au05"], &["au05"]), None);
    }

    #[test]
    fn auto_keeps_the_last_active_when_present() {
        let r = rem(Choice::Auto, BOTH, &["siri_remote", "au05"]);
        assert_eq!(pick(&r, BOTH, BOTH), Some("siri_remote"));
    }

    #[test]
    fn auto_falls_back_to_a_present_set_up_device_at_start() {
        let r = rem(Choice::Auto, BOTH, &["siri_remote", "au05"]);
        assert_eq!(pick(&r, &["au05"], BOTH), Some("au05"));
        // Recent order first, then catalog order.
        let r = rem(Choice::Auto, BOTH, &[]);
        assert_eq!(pick(&r, BOTH, BOTH), Some("au05"));
    }

    #[test]
    fn auto_waits_for_the_last_active_when_nothing_set_up_is_present() {
        let r = rem(Choice::Auto, BOTH, &["siri_remote", "au05"]);
        assert_eq!(pick(&r, &[], BOTH), Some("siri_remote"));
        assert_eq!(pick(&rem(Choice::Auto, &[], &[]), &[], BOTH), None);
    }

    #[test]
    fn not_set_up_is_never_chosen() {
        let r = rem(Choice::Auto, &["au05"], &["siri_remote", "au05"]);
        assert_eq!(pick(&r, BOTH, BOTH), Some("au05"));
        assert_eq!(pick(&r, &["siri_remote"], BOTH), Some("au05"));
        // Unknown ids are ignored.
        let r = rem(Choice::Auto, &["gone", "au05"], &["gone"]);
        assert_eq!(pick(&r, &["gone", "au05"], BOTH), Some("au05"));
        assert_eq!(pick(&r, &["gone"], BOTH), None);
    }

    #[test]
    fn no_driver_is_never_chosen() {
        let r = rem(Choice::Auto, BOTH, &["siri_remote", "au05"]);
        assert_eq!(pick(&r, BOTH, &["au05"]), Some("au05"));
        assert_eq!(pick(&r, BOTH, &[]), None);
    }

    #[test]
    fn activated_moves_to_front_without_duplicates() {
        let mut r = rem(Choice::Auto, BOTH, &["au05", "siri_remote", "au05"]);
        r.activated("siri_remote");
        assert_eq!(r.recent, ["siri_remote", "au05", "au05"]);
        let mut r = rem(Choice::Auto, BOTH, &["au05", "siri_remote"]);
        r.activated("siri_remote");
        r.activated("siri_remote");
        assert_eq!(r.recent, ["siri_remote", "au05"]);
        r.activated("new");
        assert_eq!(r.recent, ["new", "siri_remote", "au05"]);
    }

    fn check(id: &str, r: &Remembered, drivers: &[&str]) -> Result<Choice, String> {
        check_use(id, r, &|d| drivers.contains(&d))
    }

    #[test]
    fn use_rejects_unknown_ids_listing_the_valid_ones() {
        let r = Remembered::upgrade_default();
        for bad in ["sirri", "", "AU05", "tv"] {
            assert_eq!(
                check(bad, &r, BOTH),
                Err(format!(
                    "unknown device \"{bad}\" (auto, au05, siri_remote, picokey)"
                ))
            );
        }
    }

    #[test]
    fn use_rejects_a_device_without_a_driver() {
        let r = rem(Choice::Auto, BOTH, &["au05"]);
        assert_eq!(
            check("siri_remote", &r, &["au05"]),
            Err("the Apple TV Siri Remote is not supported yet".into())
        );
    }

    #[test]
    fn use_of_a_device_not_set_up_names_the_setup_command() {
        let r = Remembered::upgrade_default();
        assert_eq!(
            check("siri_remote", &r, BOTH),
            Err(
                "the Apple TV Siri Remote is not set up yet; run: agentally device setup siri_remote".into()
            )
        );
    }

    #[test]
    fn use_auto_and_use_au05_are_accepted() {
        let r = Remembered::upgrade_default();
        assert_eq!(check("auto", &r, &["au05"]), Ok(Choice::Auto));
        assert_eq!(
            check("au05", &r, &["au05"]),
            Ok(Choice::Device("au05".into()))
        );
        // `auto` needs no device at all.
        assert_eq!(
            check("auto", &rem(Choice::Auto, &[], &[]), &[]),
            Ok(Choice::Auto)
        );
    }

    fn remove(id: &str, r: &Remembered) -> Result<&'static str, String> {
        check_remove(id, r, &|d| BOTH.contains(&d)).map(|d| d.id)
    }

    #[test]
    fn check_remove_needs_a_set_up_device() {
        let r = Remembered::upgrade_default();
        let e = remove("siri_remote", &r).unwrap_err();
        assert!(e.contains("is not set up"), "{e}");
        assert_eq!(remove("tv", &r), Err(devices::unknown_device("tv")));
    }

    #[test]
    fn check_remove_refuses_the_last_au05() {
        let r = rem(Choice::Auto, &["au05"], &["au05"]);
        assert_eq!(
            remove("au05", &r),
            Err("agentally needs a device that is set up; set up another one first.".into())
        );
        let r = rem(Choice::Auto, BOTH, &["au05"]);
        assert_eq!(remove("au05", &r), Ok("au05"));
        // The remote may go even when it is the only one.
        let r = rem(Choice::Auto, &["siri_remote"], &["siri_remote"]);
        assert_eq!(remove("siri_remote", &r), Ok("siri_remote"));
    }

    #[test]
    fn forget_drops_the_device_and_its_choice() {
        let mut r = rem(
            Choice::Device("siri_remote".into()),
            BOTH,
            &["siri_remote", "au05"],
        );
        r.forget("siri_remote");
        assert_eq!(r, rem(Choice::Auto, &["au05"], &["au05"]));
        let mut r = rem(
            Choice::Device("au05".into()),
            BOTH,
            &["au05", "siri_remote"],
        );
        r.forget("siri_remote");
        assert_eq!(r, rem(Choice::Device("au05".into()), &["au05"], &["au05"]));
    }

    #[test]
    fn save_then_load_round_trips() {
        let p = tmp("roundtrip");
        for choice in [Choice::Auto, Choice::Device("siri_remote".into())] {
            let r = rem(choice, BOTH, &["siri_remote", "au05"]);
            r.save(&p).unwrap();
            assert_eq!(Remembered::load(&p), r);
        }
        assert!(std::fs::read_to_string(&p).unwrap().contains("siri_remote"));
    }
}
