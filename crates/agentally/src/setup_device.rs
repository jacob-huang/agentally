//! `agentally device setup <id>`: pair the device if it needs it, make it
//! the active one, and mark it set up on its first press. The AU05 gets
//! `agentally setup`.

use std::io::BufReader;
use std::io::IsTerminal;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agentally_api::devices::{self, DeviceKind};
use agentally_api::{Message, Request, Status};

use crate::presstest;
use crate::terminal::{self, Run};

/// How to put the remote in pairing mode.
const PAIRING: &str =
    "Put the Apple TV Siri Remote in pairing mode: hold Back (‹) + Volume Up for about \
     5 seconds, close to the computer; keep an Apple TV it knows unplugged.";
const PAIR_SECONDS: u64 = 60;
/// How long the device has to show up once it is chosen.
const PRESENT_WITHIN: Duration = Duration::from_secs(10);
/// How long to wait for the first press.
const PRESS_SECONDS: u64 = 30;

/// `device setup <id>`. `pause`: wait for Enter before exiting (in its own
/// window), and say there what went wrong.
pub fn run(path: &PathBuf, id: &str, pause: bool) -> Result<(), String> {
    let id = id.trim().to_ascii_lowercase();
    let kind = devices::find(&id).ok_or_else(|| devices::unknown_device(&id))?;
    let outcome = if kind.id == devices::AU05.id {
        // The script says itself what went wrong.
        crate::update::script_code("setup.sh", &[])
    } else {
        set_up_device(path, kind).map(|()| 0)
    };
    if pause && std::io::stdin().is_terminal() {
        if let Err(e) = &outcome {
            eprintln!("agentally: {e}");
        }
        if kind.id != devices::AU05.id {
            drain_input();
        }
        print!("\nPress Enter to close.");
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let _ = std::io::stdin().read_line(&mut String::new());
        if outcome.is_err() {
            std::process::exit(1);
        }
    }
    match outcome? {
        0 => Ok(()),
        code => std::process::exit(code),
    }
}

/// Lets the setup press's own action land (a Select tap types Return into
/// this terminal), then throws away what was typed, so it does not answer
/// "Press Enter to close." at once.
fn drain_input() {
    std::thread::sleep(Duration::from_secs(1));
    // SAFETY: flushes the input queue of descriptor 0; no memory involved.
    unsafe { libc::tcflush(0, libc::TCIFLUSH) };
}

/// `device setup <id> --window`: setup in its own terminal window.
pub fn window(path: &Path, id: &str) -> Result<(), String> {
    let id = id.trim().to_ascii_lowercase();
    devices::find(&id).ok_or_else(|| devices::unknown_device(&id))?;
    window_running(path, setup_args(&id))
}

/// A new terminal window running this `agentally` with `args`, plus
/// `--socket` when it is not the default.
pub fn window_running(path: &Path, mut args: Vec<String>) -> Result<(), String> {
    if path != agentally_api::socket_path() {
        args.extend(["--socket".into(), path.to_string_lossy().into_owned()]);
    }
    let dir = std::env::var_os("HOME")
        .map(PathBuf::from)
        .or_else(|| path.parent().map(Path::to_owned))
        .ok_or("no folder to open the terminal in")?;
    terminal::open(&Run {
        dir,
        program: std::env::current_exe().map_err(|e| e.to_string())?,
        args,
        login: false,
    })
}

/// The arguments of the setup window's own `agentally`.
fn setup_args(id: &str) -> Vec<String> {
    ["device", "setup", id, "--pause"]
        .map(String::from)
        .to_vec()
}

/// The choice to go back to when setup fails: what was active before,
/// unless that was this device chosen already (setup changed nothing);
/// automatic when nothing was active.
fn restore_to(status: &Status, id: &str) -> Option<String> {
    let Some(d) = status.device.as_ref() else {
        return Some("auto".into());
    };
    match (d.automatic, d.id == id) {
        (true, _) => Some("auto".into()),
        (false, true) => None,
        (false, false) => Some(d.id.clone()),
    }
}

/// What to press to finish setup. On the Siri Remote the Siri button: a
/// tap does nothing by default, where Select types Return (into this very
/// terminal) and Play/Pause switches to Orca.
fn press_prompt(kind: &DeviceKind) -> String {
    if kind.id == devices::SIRI_REMOTE.id {
        "Tap the Siri button on the remote (a tap does nothing by default).".into()
    } else {
        format!("Press any button on the {}.", kind.name)
    }
}

/// What to add when no press came from a remote that BlueZ had paired
/// before this run: it may have bonded with something else since.
fn stale_bond_hint(address: &str, id: &str) -> String {
    format!(
        "If it was paired with another computer or Apple TV since, remove it here with \
         `bluetoothctl remove {address}` and run agentally device setup {id} again."
    )
}

/// What failed setup says when no press came.
fn no_press_message(name: &str, was_set_up: bool) -> String {
    if was_set_up {
        format!("no press seen from the {name}")
    } else {
        format!("no press seen from the {name}; the device is not set up")
    }
}

/// The choice to go back to, taken once: by the normal end of setup or by
/// a signal, whichever comes first.
#[derive(Debug, Default)]
struct Restore(Mutex<Option<String>>);

impl Restore {
    fn new(choice: Option<String>) -> Restore {
        Restore(Mutex::new(choice))
    }

    /// Setup is over: nothing to go back to any more.
    fn disarm(&self) {
        *self.lock() = None;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Goes back with `send`, if still armed; None if there was nothing to do.
    fn run(&self, send: impl FnOnce(&str) -> Result<(), String>) -> Option<Result<(), String>> {
        // Held while sending: the other side waits, then finds nothing.
        let mut pending = self.lock();
        let choice = pending.take()?;
        Some(send(&choice))
    }
}

/// The end of setup after the switch: set up (`Ok(true)`) disarms the
/// restore; no press or an error goes back to the choice before.
fn finish(
    outcome: Result<bool, String>,
    restore: &Restore,
    send: impl FnOnce(&str) -> Result<(), String>,
    name: &str,
    was_set_up: bool,
    hint: Option<&str>,
) -> Result<(), String> {
    let error = match outcome {
        Ok(true) => {
            restore.disarm();
            return Ok(());
        }
        Ok(false) => match hint {
            Some(h) => format!("{}\n{h}", no_press_message(name, was_set_up)),
            None => no_press_message(name, was_set_up),
        },
        Err(e) => e,
    };
    if let Some(Err(e)) = restore.run(send) {
        println!("Could not go back to the device before: {e}");
    }
    Err(error)
}

/// Sends one `device.use`, `device.setup` or `device.remove`, connected and
/// with the reply read in 20 s: agentallyd answers once it has switched,
/// within 15 s.
pub(crate) fn device_request(
    path: &PathBuf,
    request: &Request,
) -> Result<(UnixStream, BufReader<UnixStream>), String> {
    let (s, r) = crate::connect(path, request)?;
    s.set_read_timeout(Some(Duration::from_secs(20))).ok();
    Ok((s, r))
}

/// `device.use <choice>`, retried while the set-up switch is still running.
fn use_choice(path: &PathBuf, choice: &str) -> Result<(), String> {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let (_s, mut r) = device_request(
            path,
            &Request::UseDevice {
                device: choice.into(),
            },
        )?;
        match crate::read_msg(&mut r)?.1 {
            Message::Ok => return Ok(()),
            Message::Error { message }
                if message == "another device switch is running" && Instant::now() < until =>
            {
                std::thread::sleep(Duration::from_millis(500));
            }
            Message::Error { message } => return Err(message),
            other => return Err(format!("unexpected reply {other:?}")),
        }
    }
}

/// From here on, Ctrl-C, a closed window or a kill goes back to the choice
/// before (if still armed) and exits with 130.
fn arm(path: &Path, restore: &Arc<Restore>) -> Result<(), String> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let mut signals = signal_hook::iterator::Signals::new([SIGINT, SIGHUP, SIGTERM])
        .map_err(|e| format!("cannot watch for signals: {e}"))?;
    let (path, restore) = (path.to_owned(), Arc::clone(restore));
    std::thread::spawn(move || {
        if signals.forever().next().is_some() {
            let _ = restore.run(|c| use_choice(&path, c));
            std::process::exit(130);
        }
    });
    Ok(())
}

pub(crate) fn status(path: &PathBuf) -> Result<Status, String> {
    match crate::simple(path, &Request::Status) {
        Ok(Message::Status { status }) => Ok(status),
        Ok(other) => Err(format!("unexpected reply {other:?}")),
        Err(e) if e.starts_with("agentallyd is not running") => {
            Err("agentallyd is not running; start it with agentally start".into())
        }
        Err(e) => Err(e),
    }
}

fn present(s: &Status, id: &str) -> bool {
    s.devices.iter().any(|k| k.id == id && k.present)
}

fn set_up(s: &Status, id: &str) -> bool {
    s.devices.iter().any(|k| k.id == id && k.set_up)
}

fn set_up_device(path: &PathBuf, kind: &DeviceKind) -> Result<(), String> {
    let before = status(path)?;
    if !before
        .devices
        .iter()
        .any(|k| k.id == kind.id && k.supported)
    {
        return Err(format!(
            "this agentallyd cannot drive the {} yet; update agentally",
            kind.name
        ));
    }
    // Paired before this run (Linux): its address, for the hint should no
    // press come.
    let paired_before = if !present(&before, kind.id) && kind.id == devices::SIRI_REMOTE.id {
        pair()?
    } else {
        None
    };
    let hint = paired_before.map(|a| stale_bond_hint(&a, kind.id));

    // Active once agentallyd answers; set up on its first press.
    let was_set_up = set_up(&before, kind.id);
    let restore = Arc::new(Restore::new(restore_to(&before, kind.id)));
    // Armed before the request: a signal while it switches still goes
    // back (`use_choice` waits for the switch to end).
    arm(path, &restore)?;
    let request = Request::SetUpDevice {
        device: kind.id.into(),
    };
    let (_s, mut r) = match device_request(path, &request) {
        Ok(c) => c,
        Err(e) => {
            restore.disarm();
            return Err(e);
        }
    };
    // Any error from here on may leave the device switched: go back.
    let outcome = (|| {
        let reply = crate::read_msg(&mut r)
            .map_err(|e| format!("no answer from agentallyd to the set-up request ({e})"))?;
        match reply.1 {
            Message::Ok => {}
            Message::Error { message } => return Err(message),
            other => {
                return Err(format!(
                    "unexpected reply {other:?} (is agentallyd older than this agentally?)"
                ))
            }
        }
        after_switch(path, kind, was_set_up)
    })();
    finish(
        outcome,
        &restore,
        |c| use_choice(path, c),
        kind.name,
        was_set_up,
        hint.as_deref(),
    )
}

/// Waits for the device, then for its first press: whether it came.
fn after_switch(path: &PathBuf, kind: &DeviceKind, was_set_up: bool) -> Result<bool, String> {
    let until = Instant::now() + PRESENT_WITHIN;
    let mut now = status(path)?;
    while !present(&now, kind.id) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(250));
        now = status(path)?;
    }
    if let Some(e) = &now.device_error {
        println!("{e}");
    }
    if !present(&now, kind.id) {
        println!("The {} is not connected yet; a press wakes it.", kind.name);
    }

    println!("{}", press_prompt(kind));
    let pressed = presstest::wait_for(path, kind.id, PRESS_SECONDS)? == 0;
    let after = status(path).ok();
    // A press before the wait began (one that woke it) set it up as well.
    let marked = !was_set_up && after.as_ref().is_some_and(|s| set_up(s, kind.id));
    if pressed || marked {
        println!("{} set up; agentally drives it now.", kind.name);
        return Ok(true);
    }
    // Why, if the driver knows and has not said so above.
    if let Some(e) = after.and_then(|s| s.device_error) {
        if now.device_error.as_ref() != Some(&e) {
            println!("{e}");
        }
    }
    Ok(false)
}

/// Pairs the remote unless BlueZ has it paired already; then its address.
#[cfg(target_os = "linux")]
fn pair() -> Result<Option<String>, String> {
    if let Some(address) = crate::pair_linux::paired()? {
        println!("The Apple TV Siri Remote is paired but not connected: press any button on it.");
        return Ok(Some(address));
    }
    println!("{PAIRING}");
    crate::pair_linux::pair(Duration::from_secs(PAIR_SECONDS))?;
    Ok(None)
}

/// The CoreBluetooth helper in the app, next to this program.
#[cfg(target_os = "macos")]
fn pair() -> Result<Option<String>, String> {
    use std::process::{Command, Stdio};
    println!("{PAIRING}");
    let helper = std::env::current_exe()
        .and_then(|e| e.canonicalize())
        .map_err(|e| e.to_string())?
        .with_file_name("agentally-siri-pair");
    if !helper.is_file() {
        return Err(format!(
            "{} is missing: pairing needs agentally installed as the app",
            helper.display()
        ));
    }
    let status = Command::new(&helper)
        .args(["--seconds", &PAIR_SECONDS.to_string(), "--exit-when-paired"])
        .stdout(Stdio::null())
        .status()
        .map_err(|e| format!("{}: {e}", helper.display()))?;
    match status.code() {
        Some(0) => Ok(None),
        Some(2) => Err(
            "allow Bluetooth for Terminal (or Agentally) in System Settings > Privacy & \
             Security > Bluetooth, then run this again"
                .into(),
        ),
        Some(3) => Err("Bluetooth is off: turn it on, then run this again".into()),
        Some(1) => Err(format!(
            "no Apple TV Siri Remote in pairing mode came close enough within {PAIR_SECONDS} s; hold \
             Back (‹) + Volume Up for about 5 seconds, close to the computer, and run this again"
        )),
        _ => Err(format!("{} failed ({status})", helper.display())),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn pair() -> Result<Option<String>, String> {
    Err("pairing the Apple TV Siri Remote works on Linux and macOS only".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentally_api::DeviceInfo;

    #[test]
    fn setup_window_runs_setup_with_pause() {
        assert_eq!(
            setup_args("siri_remote"),
            ["device", "setup", "siri_remote", "--pause"]
        );
    }

    fn info(id: &str, automatic: bool) -> DeviceInfo {
        DeviceInfo {
            id: id.into(),
            name: "x".into(),
            controls: vec![],
            lights: true,
            battery: true,
            settings: true,
            automatic,
        }
    }

    #[test]
    fn a_failed_setup_goes_back_to_the_previous_choice() {
        let mut s = Status {
            device: Some(info("au05", true)),
            ..Default::default()
        };
        assert_eq!(restore_to(&s, "siri_remote").as_deref(), Some("auto"));
        s.device = Some(info("au05", false));
        assert_eq!(restore_to(&s, "siri_remote").as_deref(), Some("au05"));
        // Nothing active before: back to automatic.
        s.device = None;
        assert_eq!(restore_to(&s, "siri_remote").as_deref(), Some("auto"));
        // Set up and chosen already: setup switched nothing.
        s.device = Some(info("siri_remote", false));
        assert_eq!(restore_to(&s, "siri_remote"), None);
        // Active only automatically: setup made it the choice.
        s.device = Some(info("siri_remote", true));
        assert_eq!(restore_to(&s, "siri_remote").as_deref(), Some("auto"));
    }

    #[test]
    fn no_press_says_not_set_up_only_when_it_was_not() {
        assert_eq!(
            no_press_message("Apple TV Siri Remote", false),
            "no press seen from the Apple TV Siri Remote; the device is not set up"
        );
        assert_eq!(
            no_press_message("Apple TV Siri Remote", true),
            "no press seen from the Apple TV Siri Remote"
        );
    }

    #[test]
    fn setup_asks_for_the_siri_button() {
        assert_eq!(
            press_prompt(&devices::SIRI_REMOTE),
            "Tap the Siri button on the remote (a tap does nothing by default)."
        );
        assert_eq!(
            press_prompt(&devices::AU05),
            "Press any button on the Ulanzi Vibekey AU05."
        );
    }

    #[test]
    fn a_stale_bond_hint_names_the_address() {
        assert_eq!(
            stale_bond_hint("AA:BB:CC:DD:EE:FF", "siri_remote"),
            "If it was paired with another computer or Apple TV since, remove it here with \
             `bluetoothctl remove AA:BB:CC:DD:EE:FF` and run agentally device setup siri_remote \
             again."
        );
    }

    #[test]
    fn no_press_from_a_remote_paired_before_adds_the_hint() {
        let restore = Restore::new(Some("au05".into()));
        let r = finish(
            Ok(false),
            &restore,
            |_| Ok(()),
            "Apple TV Siri Remote",
            false,
            Some("the hint"),
        );
        assert_eq!(
            r,
            Err(
                "no press seen from the Apple TV Siri Remote; the device is not set up\nthe hint"
                    .into()
            )
        );
        // Not on other errors.
        let restore = Restore::new(Some("au05".into()));
        let r = finish(
            Err("timed out".into()),
            &restore,
            |_| Ok(()),
            "Apple TV Siri Remote",
            false,
            Some("the hint"),
        );
        assert_eq!(r, Err("timed out".into()));
    }

    /// `finish` with a sender that records what it was asked.
    fn finished(
        outcome: Result<bool, String>,
        was_set_up: bool,
    ) -> (Result<(), String>, Vec<String>, Restore) {
        let restore = Restore::new(Some("au05".into()));
        let sent = std::cell::RefCell::new(Vec::new());
        let r = finish(
            outcome,
            &restore,
            |c| {
                sent.borrow_mut().push(c.to_owned());
                Ok(())
            },
            "Apple TV Siri Remote",
            was_set_up,
            None,
        );
        (r, sent.into_inner(), restore)
    }

    #[test]
    fn setup_goes_back_on_no_press_and_on_errors_once() {
        let (r, sent, restore) = finished(Ok(true), false);
        assert_eq!(r, Ok(()));
        assert!(sent.is_empty());
        // Disarmed: a late signal does nothing.
        assert_eq!(restore.run(|_| panic!("sent after success")), None);

        let (r, sent, restore) = finished(Ok(false), false);
        assert_eq!(
            r,
            Err("no press seen from the Apple TV Siri Remote; the device is not set up".into())
        );
        assert_eq!(sent, ["au05"]);
        assert_eq!(restore.run(|_| panic!("sent twice")), None);

        let (r, sent, _) = finished(Ok(false), true);
        assert_eq!(r, Err("no press seen from the Apple TV Siri Remote".into()));
        assert_eq!(sent, ["au05"]);

        // A timed-out reply or a lost daemon after the switch: back as well.
        let (r, sent, restore) = finished(Err("timed out".into()), false);
        assert_eq!(r, Err("timed out".into()));
        assert_eq!(sent, ["au05"]);
        assert_eq!(restore.run(|_| panic!("sent twice")), None);
    }

    #[test]
    fn a_signal_restores_once_and_nothing_after_disarm() {
        let restore = Restore::new(Some("auto".into()));
        let mut sent = Vec::new();
        assert_eq!(
            restore.run(|c| {
                sent.push(c.to_owned());
                Ok(())
            }),
            Some(Ok(()))
        );
        assert_eq!(sent, ["auto"]);
        assert_eq!(restore.run(|_| panic!("twice")), None);
        let restore = Restore::new(Some("auto".into()));
        restore.disarm();
        assert_eq!(restore.run(|_| panic!("after disarm")), None);
        assert_eq!(
            Restore::new(None).run(|_| panic!("nothing to restore")),
            None
        );
    }
}
