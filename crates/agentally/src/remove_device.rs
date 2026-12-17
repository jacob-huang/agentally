//! `agentally device remove <id>`: take a device off this computer, so it
//! can be set up on another one. agentallyd unpairs it where it can (BlueZ
//! on Linux), drops it from the set-up devices and switches away from it;
//! on macOS the user forgets the remote in Bluetooth settings first, since
//! macOS has no public call to unpair.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use agentally_api::devices::{self, DeviceKind};
use agentally_api::{Message, Request, Status};

use crate::setup_device;

/// What an agentallyd that predates `device.remove` is told to do.
const UPDATE: &str = "this agentallyd does not know device.remove; update agentally";
/// The daemon's refusal of the last set-up AU05 (`selection::check_remove`).
const LAST_DEVICE: &str = "agentally needs a device that is set up; set up another one first.";

/// Bluetooth settings on macOS.
#[cfg(target_os = "macos")]
const BLUETOOTH_SETTINGS: &str = "x-apple.systempreferences:com.apple.BluetoothSettings";
/// How long to wait for the user to forget the remote, and how often to look.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const FORGET_WITHIN: Duration = Duration::from_secs(120);
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const POLL: Duration = Duration::from_secs(2);

/// `device remove <id>`. `yes`: do not ask. `pause`: wait for Enter before
/// exiting (in its own window), and say there what went wrong.
pub fn run(path: &PathBuf, id: &str, yes: bool, pause: bool) -> Result<(), String> {
    let id = id.trim().to_ascii_lowercase();
    let kind = devices::find(&id).ok_or_else(|| devices::unknown_device(&id))?;
    // Lines typed while waiting for the remote to be forgotten (macOS): the
    // pause below reads them from here, not from stdin.
    let mut enter = None;
    let outcome = remove(path, kind, yes, &mut enter);
    if pause && std::io::stdin().is_terminal() {
        if let Err(e) = &outcome {
            eprintln!("agentally: {e}");
        }
        print!("\nPress Enter to close.");
        let _ = std::io::Write::flush(&mut std::io::stdout());
        match enter {
            Some(rx) => {
                // An Enter typed before this prompt does not close it.
                while rx.try_recv().is_ok() {}
                let _ = rx.recv();
            }
            None => {
                let _ = std::io::stdin().read_line(&mut String::new());
            }
        }
        if outcome.is_err() {
            std::process::exit(1);
        }
    }
    outcome
}

fn remove(
    path: &PathBuf,
    kind: &DeviceKind,
    yes: bool,
    enter: &mut Option<Receiver<()>>,
) -> Result<(), String> {
    check(&setup_device::status(path)?, kind)?;
    if needs_confirmation(yes, std::io::stdin().is_terminal())? {
        print!(
            "Remove the {} from this computer? It stops working here until you set it up \
             again. [y/N] ",
            kind.name
        );
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|e| e.to_string())?;
        if !confirmed(&answer) {
            println!("Nothing removed.");
            return Ok(());
        }
    }
    #[cfg(target_os = "macos")]
    if kind.id == devices::SIRI_REMOTE.id {
        forget_in_settings(kind, enter)?;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = enter;

    let (_s, mut r) = setup_device::device_request(
        path,
        &Request::RemoveDevice {
            device: kind.id.into(),
        },
    )?;
    match crate::read_msg(&mut r)?.1 {
        Message::Ok => {}
        Message::Error { message } => return Err(remove_error(&message)),
        other => {
            return Err(format!(
                "unexpected reply {other:?} (is agentallyd older than this agentally?)"
            ))
        }
    }
    println!("{}", done_message(kind));
    Ok(())
}

/// `device remove <id> --window`: remove in its own terminal window, where
/// it can ask.
pub fn window(path: &Path, id: &str) -> Result<(), String> {
    let id = id.trim().to_ascii_lowercase();
    devices::find(&id).ok_or_else(|| devices::unknown_device(&id))?;
    setup_device::window_running(path, remove_args(&id))
}

/// The arguments of the remove window's own `agentally`.
fn remove_args(id: &str) -> Vec<String> {
    ["device", "remove", id, "--pause"]
        .map(String::from)
        .to_vec()
}

/// Whether agentallyd would take the device off, in its own words: one
/// that is set up, and not the AU05 while no other device is.
fn check(status: &Status, kind: &DeviceKind) -> Result<(), String> {
    if status.devices.is_empty() {
        return Err(UPDATE.into());
    }
    if !status.devices.iter().any(|k| k.id == kind.id && k.set_up) {
        return Err(format!("the {} is not set up", kind.name));
    }
    let another = status
        .devices
        .iter()
        .any(|k| k.id != kind.id && k.set_up && k.supported);
    if kind.id == devices::AU05.id && !another {
        return Err(LAST_DEVICE.into());
    }
    Ok(())
}

/// Whether to ask first: not with `--yes`; without a terminal to ask in,
/// only with `--yes`.
fn needs_confirmation(yes: bool, tty: bool) -> Result<bool, String> {
    match (yes, tty) {
        (true, _) => Ok(false),
        (false, true) => Ok(true),
        (false, false) => Err("add --yes to remove without asking".into()),
    }
}

/// `y` or `yes`, in any case.
pub(crate) fn confirmed(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// An older agentallyd does not know the request at all.
fn remove_error(e: &str) -> String {
    if e.contains("unknown variant `device.remove`") {
        UPDATE.into()
    } else {
        e.into()
    }
}

fn done_message(kind: &DeviceKind) -> String {
    format!(
        "Done. On the other computer: agentally device setup {}, or Set up {}… in its menu.",
        kind.id, kind.name
    )
}

/// How to wait for the remote to be forgotten in Bluetooth settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
enum WaitPlan {
    /// macOS listed it: until it no longer does, or Enter.
    UntilGoneOrEnter,
    /// macOS did not list it (a remote paired through CoreBluetooth may
    /// not show up there): only the user can say it is done.
    EnterOnly,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn wait_plan(listed_at_start: bool) -> WaitPlan {
    if listed_at_start {
        WaitPlan::UntilGoneOrEnter
    } else {
        WaitPlan::EnterOnly
    }
}

/// Waits up to `timeout`: true once `listed` says the remote is gone (with
/// [`WaitPlan::UntilGoneOrEnter`]) or Enter comes. `listed` answers None
/// when it cannot tell, which is never "gone".
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn wait_until(
    plan: WaitPlan,
    mut listed: impl FnMut() -> Option<bool>,
    enter: &Receiver<()>,
    timeout: Duration,
    every: Duration,
) -> bool {
    let until = Instant::now() + timeout;
    loop {
        if plan == WaitPlan::UntilGoneOrEnter && listed() == Some(false) {
            return true;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        match enter.recv_timeout(every.min(left)) {
            Ok(()) => return true,
            Err(RecvTimeoutError::Timeout) => {}
            // No more input: only the list can still end the wait.
            Err(RecvTimeoutError::Disconnected) if plan == WaitPlan::EnterOnly => return false,
            Err(RecvTimeoutError::Disconnected) => std::thread::sleep(every.min(left)),
        }
    }
}

/// Whether `system_profiler SPBluetoothDataType -json` lists an Apple TV
/// Siri Remote (vendor 0x004C, product 0x0314), connected or not.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn bluetooth_lists_remote(json: &str) -> bool {
    lists_remote(json).unwrap_or(false)
}

/// [`bluetooth_lists_remote`], None when the output is not the expected
/// shape.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn lists_remote(json: &str) -> Option<bool> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let controller = v.get("SPBluetoothDataType")?.get(0)?;
    let is = |d: &serde_json::Value, field: &str, want: &str| {
        d.get(field)
            .and_then(serde_json::Value::as_str)
            .is_some_and(|v| v.trim().eq_ignore_ascii_case(want))
    };
    Some(
        ["device_connected", "device_not_connected"]
            .iter()
            .filter_map(|k| controller.get(k)?.as_array())
            .flatten()
            .filter_map(serde_json::Value::as_object)
            .flat_map(|named| named.values())
            .any(|d| is(d, "device_vendorID", "0x004C") && is(d, "device_productID", "0x0314")),
    )
}

/// Opens Bluetooth settings and waits until the user has forgotten the
/// remote there.
#[cfg(target_os = "macos")]
fn forget_in_settings(kind: &DeviceKind, enter: &mut Option<Receiver<()>>) -> Result<(), String> {
    // Unreadable counts as not listed: then only Enter ends the wait.
    let listed_at_start = bluetooth_profile().is_some_and(|j| bluetooth_lists_remote(&j));
    let opened = std::process::Command::new("/usr/bin/open")
        .arg(BLUETOOTH_SETTINGS)
        .status();
    if !opened.is_ok_and(|s| s.success()) {
        println!("Open System Settings > Bluetooth.");
    }
    println!("Forget the remote there: click ⓘ next to it, then Forget This Device.");
    println!("Press Enter once it is forgotten (or if it is not listed).");
    let rx = enter.insert(enter_lines());
    let plan = wait_plan(listed_at_start);
    if wait_until(
        plan,
        || bluetooth_profile().and_then(|j| lists_remote(&j)),
        rx,
        FORGET_WITHIN,
        POLL,
    ) {
        Ok(())
    } else {
        Err(not_forgotten(plan, kind.name, FORGET_WITHIN))
    }
}

/// What a wait that ran out says: still listed in Bluetooth settings, or
/// (never listed, only Enter could end it) that no answer came.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn not_forgotten(plan: WaitPlan, name: &str, within: Duration) -> String {
    match plan {
        WaitPlan::UntilGoneOrEnter => {
            format!("the {name} is still paired in Bluetooth settings; it stays set up")
        }
        WaitPlan::EnterOnly => format!(
            "no answer within {} minutes; the {name} stays set up",
            within.as_secs() / 60
        ),
    }
}

/// What macOS lists in Bluetooth, as JSON; None if it cannot tell.
#[cfg(target_os = "macos")]
fn bluetooth_profile() -> Option<String> {
    let out = std::process::Command::new("/usr/sbin/system_profiler")
        .args(["SPBluetoothDataType", "-json"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

/// One message per line typed, until stdin ends.
#[cfg(target_os = "macos")]
fn enter_lines() -> Receiver<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        loop {
            line.clear();
            match std::io::stdin().read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) if tx.send(()).is_err() => break,
                Ok(_) => {}
            }
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentally_api::KnownDevice;

    fn known(id: &str, set_up: bool) -> KnownDevice {
        KnownDevice {
            id: id.into(),
            name: devices::find(id).map_or(id, |d| d.name).into(),
            set_up,
            present: false,
            active: false,
            supported: true,
        }
    }

    #[test]
    fn confirmed_accepts_yes_only() {
        assert!(confirmed("y"));
        assert!(confirmed(" Yes\n"));
        assert!(confirmed("YES"));
        assert!(!confirmed(""));
        assert!(!confirmed("n"));
        assert!(!confirmed("yess"));
    }

    #[test]
    fn bluetooth_lists_remote_by_vendor_and_product() {
        let json = |product: &str| {
            format!(
                r#"{{"SPBluetoothDataType":[{{"controller_properties":{{}},
                "device_not_connected":[
                  {{"Headphones":{{"device_vendorID":"0x004C","device_productID":"0x200F"}}}},
                  {{"DJ7XXXXXXX":{{"device_address":"AA:BB:CC:DD:EE:FF",
                    "device_vendorID":"0x004c","device_productID":"{product}"}}}}
                ]}}]}}"#
            )
        };
        assert!(bluetooth_lists_remote(&json("0x0314")));
        assert!(!bluetooth_lists_remote(&json("0x200F")));
        // Connected counts as well.
        assert!(bluetooth_lists_remote(
            r#"{"SPBluetoothDataType":[{"device_connected":[
                {"DJ7":{"device_vendorID":"0x004C","device_productID":"0x0314"}}]}]}"#
        ));
        assert!(!bluetooth_lists_remote(
            r#"{"SPBluetoothDataType":[{"controller_properties":{}}]}"#
        ));
        assert!(!bluetooth_lists_remote("{not json"));
        // Unreadable is not "gone" while waiting.
        assert_eq!(lists_remote("{not json"), None);
        assert_eq!(lists_remote(r#"{"other":1}"#), None);
    }

    #[test]
    fn done_message_names_the_setup_command() {
        assert_eq!(
            done_message(&devices::SIRI_REMOTE),
            "Done. On the other computer: agentally device setup siri_remote, or Set up Apple \
             TV Siri Remote… in its menu."
        );
    }

    #[test]
    fn macos_wait_needs_enter_when_not_listed() {
        assert_eq!(wait_plan(false), WaitPlan::EnterOnly);
        assert_eq!(wait_plan(true), WaitPlan::UntilGoneOrEnter);
    }

    #[test]
    fn waiting_ends_when_gone_or_on_enter_never_on_its_own() {
        let short = Duration::from_millis(50);
        let every = Duration::from_millis(1);
        // Listed, then unreadable (not gone), then gone.
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut answers = vec![Some(true), None, Some(false)].into_iter();
        assert!(wait_until(
            WaitPlan::UntilGoneOrEnter,
            || answers.next().unwrap_or(Some(true)),
            &rx,
            Duration::from_secs(5),
            every,
        ));
        // Never gone, no Enter: times out.
        assert!(!wait_until(
            WaitPlan::UntilGoneOrEnter,
            || Some(true),
            &rx,
            short,
            every
        ));
        // Not listed at start: the list is not asked, only Enter counts.
        let mut asked = 0;
        assert!(!wait_until(
            WaitPlan::EnterOnly,
            || {
                asked += 1;
                Some(false)
            },
            &rx,
            short,
            every,
        ));
        assert_eq!(asked, 0);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(()).unwrap();
        assert!(wait_until(
            WaitPlan::EnterOnly,
            || Some(false),
            &rx,
            short,
            every
        ));
        // No more input: Enter can never come.
        drop(tx);
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        drop(tx);
        assert!(!wait_until(
            WaitPlan::EnterOnly,
            || Some(false),
            &rx,
            Duration::from_secs(60),
            every
        ));
    }

    #[test]
    fn a_timeout_says_still_paired_only_when_it_was_listed() {
        let name = devices::SIRI_REMOTE.name;
        assert_eq!(
            not_forgotten(WaitPlan::UntilGoneOrEnter, name, FORGET_WITHIN),
            "the Apple TV Siri Remote is still paired in Bluetooth settings; it stays set up"
        );
        assert_eq!(
            not_forgotten(WaitPlan::EnterOnly, name, FORGET_WITHIN),
            "no answer within 2 minutes; the Apple TV Siri Remote stays set up"
        );
    }

    #[test]
    fn old_daemon_remove_says_update() {
        let old = "bad request: unknown variant `device.remove`, expected one of `status`, \
                   `device.use`";
        assert_eq!(
            remove_error(old),
            "this agentallyd does not know device.remove; update agentally"
        );
        assert_eq!(
            remove_error("the Apple TV Siri Remote is not set up"),
            "the Apple TV Siri Remote is not set up"
        );
    }

    #[test]
    fn no_tty_needs_yes() {
        assert_eq!(
            needs_confirmation(false, false),
            Err("add --yes to remove without asking".into())
        );
        assert_eq!(needs_confirmation(true, false), Ok(false));
        assert_eq!(needs_confirmation(true, true), Ok(false));
        assert_eq!(needs_confirmation(false, true), Ok(true));
    }

    #[test]
    fn only_a_set_up_device_can_go_and_not_the_last_au05() {
        let s = |list: Vec<KnownDevice>| Status {
            devices: list,
            ..Default::default()
        };
        let both = s(vec![known("au05", true), known("siri_remote", true)]);
        assert_eq!(check(&both, &devices::SIRI_REMOTE), Ok(()));
        assert_eq!(check(&both, &devices::AU05), Ok(()));
        let au05 = s(vec![known("au05", true), known("siri_remote", false)]);
        assert_eq!(
            check(&au05, &devices::SIRI_REMOTE),
            Err("the Apple TV Siri Remote is not set up".into())
        );
        assert_eq!(
            check(&au05, &devices::AU05),
            Err("agentally needs a device that is set up; set up another one first.".into())
        );
        // A set-up device this agentallyd cannot drive does not count.
        let mut unsupported = known("siri_remote", true);
        unsupported.supported = false;
        assert!(check(&s(vec![known("au05", true), unsupported]), &devices::AU05).is_err());
        // An agentallyd that lists no devices predates device.remove.
        assert_eq!(
            check(&s(vec![]), &devices::AU05),
            Err("this agentallyd does not know device.remove; update agentally".into())
        );
    }

    #[test]
    fn remove_window_runs_remove_with_pause() {
        assert_eq!(
            remove_args("siri_remote"),
            ["device", "remove", "siri_remote", "--pause"]
        );
    }
}
