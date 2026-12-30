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

#[cfg(target_os = "linux")]
use crate::pair_linux::PairedRemote;
use crate::presstest;
use crate::terminal::{self, Run};

/// The remote BlueZ has paired (Linux only).
#[cfg(not(target_os = "linux"))]
#[allow(dead_code)]
struct PairedRemote {
    address: String,
    name: String,
}

/// How to put the remote in pairing mode.
const PAIRING: &str =
    "Put the Apple TV Siri Remote in pairing mode: hold Back (‹) + Volume Up for about \
     5 seconds, close to the computer; keep an Apple TV it knows unplugged.";
pub(crate) const PAIR_SECONDS: u64 = 60;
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

/// The choice to go back to when setup fails: what was active before
/// (this device itself when it was chosen already: the `device.use` then
/// switches nothing but ends agentallyd's wait for its first press);
/// automatic when nothing was active.
fn restore_to(status: &Status, id: &str) -> Option<String> {
    let Some(d) = status.device.as_ref() else {
        return Some("auto".into());
    };
    match (d.automatic, d.id == id) {
        (true, _) => Some("auto".into()),
        (false, true) => Some(id.into()),
        (false, false) => Some(d.id.clone()),
    }
}

/// What to press to finish setup: a control whose tap does nothing by
/// default. On the Siri Remote the Siri button (Select types Return into
/// this very terminal, Play/Pause switches to Orca); on the PicoKey
/// push-to-talk (Yes types Return, No types Escape).
fn press_prompt(kind: &DeviceKind) -> String {
    if kind.id == devices::SIRI_REMOTE.id {
        "Tap the Siri button on the remote (a tap does nothing by default).".into()
    } else if kind.id == devices::PICOKEY.id {
        "Tap the push-to-talk key on the PicoKey (a tap does nothing by default).".into()
    } else {
        format!("Press any button on the {}.", kind.name)
    }
}

/// What setup says while the device is not there yet. The PicoKey is a
/// USB device (its cable, or the wireless one's receiver), with nothing to
/// wake.
fn not_connected_note(kind: &DeviceKind) -> String {
    if kind.id == devices::PICOKEY.id {
        format!(
            "The {} is not plugged in; plug it in over USB, or plug in its 2.4 GHz receiver.",
            kind.name
        )
    } else {
        format!("The {} is not connected yet; a press wakes it.", kind.name)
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

/// How setup ended after the switch.
#[derive(Debug, PartialEq)]
enum Setup {
    /// Set up: agentally drives it now.
    Done,
    /// No press came in time.
    NoPress,
    /// The user kept the paired remote rather than replace it with another
    /// one in pairing mode (Linux).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Unchanged,
}

/// The end of setup after the switch: set up disarms the restore; no
/// press, a declined replace or an error goes back to the choice before.
fn finish(
    outcome: Result<Setup, String>,
    restore: &Restore,
    send: impl FnOnce(&str) -> Result<(), String>,
    name: &str,
    was_set_up: bool,
    hint: Option<&str>,
) -> Result<(), String> {
    let error = match outcome {
        Ok(Setup::Done) => {
            restore.disarm();
            return Ok(());
        }
        Ok(Setup::Unchanged) => {
            if let Some(Err(e)) = restore.run(send) {
                println!("Could not go back to the device before: {e}");
            }
            return Ok(());
        }
        Ok(Setup::NoPress) => match hint {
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
    // Paired before this run (Linux): its address, to tell another remote
    // in pairing mode from it, and for the hint should no press come.
    let was_present = present(&before, kind.id);
    let paired_before = if kind.id == devices::SIRI_REMOTE.id {
        pair(was_present)?
    } else {
        None
    };
    let hint = paired_before
        .as_ref()
        .filter(|_| !was_present)
        .map(|p| stale_bond_hint(&p.address, kind.id));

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
    let outcome = setup_reply(&mut r)
        .and_then(|()| after_switch(path, kind, was_set_up, paired_before.as_ref()));
    finish(
        outcome,
        &restore,
        |c| use_choice(path, c),
        kind.name,
        was_set_up,
        hint.as_deref(),
    )
}

/// agentallyd's answer to `device.setup`.
fn setup_reply(r: &mut BufReader<UnixStream>) -> Result<(), String> {
    let reply = crate::read_msg(r)
        .map_err(|e| format!("no answer from agentallyd to the set-up request ({e})"))?;
    match reply.1 {
        Message::Ok => Ok(()),
        Message::Error { message } => Err(message),
        other => Err(format!(
            "unexpected reply {other:?} (is agentallyd older than this agentally?)"
        )),
    }
}

/// Waits for the device, then for its first press. `paired` (Linux): the
/// remote BlueZ had paired before, while another remote in pairing mode may
/// come instead and replace it.
fn after_switch(
    path: &PathBuf,
    kind: &DeviceKind,
    was_set_up: bool,
    paired: Option<&PairedRemote>,
) -> Result<Setup, String> {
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
        println!("{}", not_connected_note(kind));
    }

    println!("{}", press_prompt(kind));
    // Only the press wait off Linux.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(clippy::infallible_destructuring_match)
    )]
    let pressed = match press_or_other(path, kind.id, paired.map(|p| p.address.as_str()))? {
        Raced::Pressed(p) => p,
        #[cfg(target_os = "linux")]
        Raced::Other(identity) => match paired {
            Some(p) => return other_remote(path, kind, p, &identity),
            None => false,
        },
    };
    let after = status(path).ok();
    // A press before the wait began (one that woke it) set it up as well.
    let marked = !was_set_up && after.as_ref().is_some_and(|s| set_up(s, kind.id));
    if pressed || marked {
        println!("{} set up; agentally drives it now.", kind.name);
        return Ok(Setup::Done);
    }
    // Why, if the driver knows and has not said so above.
    if let Some(e) = after.and_then(|s| s.device_error) {
        if now.device_error.as_ref() != Some(&e) {
            println!("{e}");
        }
    }
    Ok(Setup::NoPress)
}

/// What ended the wait for the first press.
#[derive(Debug, PartialEq)]
enum Raced {
    /// The wait itself: whether a press came.
    Pressed(bool),
    /// Another remote in pairing mode (Linux): its identity address.
    #[cfg(target_os = "linux")]
    Other(String),
}

/// One thread's answer in [`press_or_other`].
#[cfg(target_os = "linux")]
enum Answer {
    Press(Result<u8, String>),
    Other(Result<Option<String>, String>),
}

/// Whether an answer ends the wait: the press wait always does, the watch
/// for another remote only when it found one.
#[cfg(target_os = "linux")]
fn settle(answer: Answer) -> Option<Result<Raced, String>> {
    match answer {
        Answer::Press(r) => Some(r.map(|code| Raced::Pressed(code == 0))),
        Answer::Other(Ok(Some(path))) => Some(Ok(Raced::Other(path))),
        Answer::Other(_) => None,
    }
}

/// The wait for the first press, and with `paired` (the address of the
/// remote BlueZ has paired) a watch for another remote in pairing mode, each
/// on its own thread: the first to settle wins, and the other stops.
#[cfg(target_os = "linux")]
fn press_or_other(path: &PathBuf, id: &str, paired: Option<&str>) -> Result<Raced, String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    let stop = AtomicBool::new(false);
    let Some(address) = paired else {
        return presstest::wait_for(path, id, PRESS_SECONDS, &stop).map(|c| Raced::Pressed(c == 0));
    };
    let (tx, rx) = mpsc::channel();
    std::thread::scope(|scope| {
        let (stop, press) = (&stop, tx.clone());
        scope.spawn(move || {
            let _ = press.send(Answer::Press(presstest::wait_for(
                path,
                id,
                PRESS_SECONDS,
                stop,
            )));
        });
        scope.spawn(move || {
            let found =
                crate::pair_linux::watch_other(address, Duration::from_secs(PRESS_SECONDS), stop);
            let _ = tx.send(Answer::Other(found));
        });
        let result = loop {
            // The press wait always answers, so this ends.
            let Ok(answer) = rx.recv() else {
                break Err("the wait for a press ended without an answer".into());
            };
            if let Answer::Other(Err(e)) = &answer {
                println!("Not looking for another remote ({e}).");
            }
            if let Some(r) = settle(answer) {
                break r;
            }
        };
        // The other thread sees this within a quarter second; the scope
        // waits for it (discovery ends with it).
        stop.store(true, Ordering::Relaxed);
        result
    })
}

#[cfg(not(target_os = "linux"))]
fn press_or_other(path: &PathBuf, id: &str, _paired: Option<&str>) -> Result<Raced, String> {
    let stop = std::sync::atomic::AtomicBool::new(false);
    presstest::wait_for(path, id, PRESS_SECONDS, &stop).map(|c| Raced::Pressed(c == 0))
}

/// Whether to replace the paired remote: only on a yes typed in a terminal
/// (`read` gives the line); `--yes` does not apply.
#[cfg(target_os = "linux")]
fn wants_replace(tty: bool, read: impl FnOnce() -> String) -> bool {
    tty && crate::remove_device::confirmed(&read())
}

/// What setup says when BlueZ has a remote paired already.
#[cfg(target_os = "linux")]
fn already_paired(name: &str) -> String {
    format!(
        "A remote is already paired ({name}): press any button on it. To set up a different \
         remote instead, put that one in pairing mode."
    )
}

/// The question before replacing the paired remote.
#[cfg(target_os = "linux")]
fn replace_question(name: &str) -> String {
    format!("Replace the paired remote {name} with this one? [y/N] ")
}

/// Another remote in pairing mode came first: on a yes, unpair `paired`,
/// pair the remote with `identity` and set it up from the start
/// (agentallyd may have dropped the setup while no remote was paired).
#[cfg(target_os = "linux")]
fn other_remote(
    path: &PathBuf,
    kind: &DeviceKind,
    paired: &PairedRemote,
    identity: &str,
) -> Result<Setup, String> {
    use std::io::Write;
    let tty = std::io::stdin().is_terminal();
    if tty {
        // A Select press types Return here: it must not answer.
        // SAFETY: flushes the input queue of descriptor 0; no memory involved.
        unsafe { libc::tcflush(0, libc::TCIFLUSH) };
        print!("{}", replace_question(&paired.name));
        let _ = std::io::stdout().flush();
    } else {
        println!(
            "Another {} is in pairing mode; replacing the paired one needs a terminal.",
            kind.name
        );
    }
    let read = || {
        let mut answer = String::new();
        let _ = std::io::stdin().read_line(&mut answer);
        answer
    };
    if !wants_replace(tty, read) {
        println!("Nothing changed.");
        return Ok(Setup::Unchanged);
    }
    crate::pair_linux::replace(&paired.name, identity)?;
    let was_set_up = set_up(&status(path)?, kind.id);
    let (_s, mut r) = device_request(
        path,
        &Request::SetUpDevice {
            device: kind.id.into(),
        },
    )?;
    setup_reply(&mut r)?;
    match after_switch(path, kind, was_set_up, None)? {
        // Without the hint about the remote paired before.
        Setup::NoPress => Err(no_press_message(kind.name, was_set_up)),
        s => Ok(s),
    }
}

/// The remote BlueZ has paired already, if any; otherwise pairs one,
/// unless agentallyd has the remote `present` (and BlueZ did not answer).
#[cfg(target_os = "linux")]
fn pair(present: bool) -> Result<Option<PairedRemote>, String> {
    match crate::pair_linux::paired() {
        Ok(Some(remote)) => {
            println!("{}", already_paired(&remote.name));
            Ok(Some(remote))
        }
        Ok(None) | Err(_) if present => Ok(None),
        Ok(None) => {
            println!("{PAIRING}");
            crate::pair_linux::pair(Duration::from_secs(PAIR_SECONDS))?;
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// The CoreBluetooth helper in the app, next to this program, unless
/// agentallyd has the remote `present`.
#[cfg(target_os = "macos")]
fn pair(present: bool) -> Result<Option<PairedRemote>, String> {
    use std::process::{Command, Stdio};
    if present {
        return Ok(None);
    }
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
fn pair(present: bool) -> Result<Option<PairedRemote>, String> {
    if present {
        return Ok(None);
    }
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
        // Set up and chosen already: setup switched nothing, but the
        // `device.use` ends the daemon's wait for a press.
        s.device = Some(info("siri_remote", false));
        assert_eq!(
            restore_to(&s, "siri_remote").as_deref(),
            Some("siri_remote")
        );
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
    fn setup_asks_for_the_talk_key() {
        assert_eq!(
            press_prompt(&devices::PICOKEY),
            "Tap the push-to-talk key on the PicoKey (a tap does nothing by default)."
        );
    }

    #[test]
    fn setup_says_to_plug_in_the_picokey() {
        assert_eq!(
            not_connected_note(&devices::PICOKEY),
            "The SikaiCase PicoKey is not plugged in; plug it in over USB, or plug in its 2.4 GHz \
             receiver."
        );
        // Wireless devices wake on a press.
        assert_eq!(
            not_connected_note(&devices::SIRI_REMOTE),
            "The Apple TV Siri Remote is not connected yet; a press wakes it."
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
            Ok(Setup::NoPress),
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
        outcome: Result<Setup, String>,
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
        let (r, sent, restore) = finished(Ok(Setup::Done), false);
        assert_eq!(r, Ok(()));
        assert!(sent.is_empty());
        // Disarmed: a late signal does nothing.
        assert_eq!(restore.run(|_| panic!("sent after success")), None);

        let (r, sent, restore) = finished(Ok(Setup::NoPress), false);
        assert_eq!(
            r,
            Err("no press seen from the Apple TV Siri Remote; the device is not set up".into())
        );
        assert_eq!(sent, ["au05"]);
        assert_eq!(restore.run(|_| panic!("sent twice")), None);

        let (r, sent, _) = finished(Ok(Setup::NoPress), true);
        assert_eq!(r, Err("no press seen from the Apple TV Siri Remote".into()));
        assert_eq!(sent, ["au05"]);

        // A timed-out reply or a lost daemon after the switch: back as well.
        let (r, sent, restore) = finished(Err("timed out".into()), false);
        assert_eq!(r, Err("timed out".into()));
        assert_eq!(sent, ["au05"]);
        assert_eq!(restore.run(|_| panic!("sent twice")), None);
    }

    #[test]
    fn a_declined_replace_goes_back_and_succeeds() {
        let (r, sent, restore) = finished(Ok(Setup::Unchanged), false);
        assert_eq!(r, Ok(()));
        assert_eq!(sent, ["au05"]);
        assert_eq!(restore.run(|_| panic!("sent twice")), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn replacing_needs_a_terminal_and_a_yes() {
        assert!(wants_replace(true, || "y\n".into()));
        assert!(!wants_replace(true, || "\n".into()));
        assert!(!wants_replace(true, || "n\n".into()));
        // No terminal: no, without reading.
        assert!(!wants_replace(false, || panic!("read without a terminal")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_paired_remote_is_named() {
        assert_eq!(
            already_paired("H6XYZ0000001"),
            "A remote is already paired (H6XYZ0000001): press any button on it. To set up a \
             different remote instead, put that one in pairing mode."
        );
        assert_eq!(
            replace_question("H6XYZ0000001"),
            "Replace the paired remote H6XYZ0000001 with this one? [y/N] "
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_first_press_or_other_remote_ends_the_race() {
        let over = |a| match settle(a) {
            Some(Ok(r)) => Some(r),
            Some(Err(e)) => panic!("error {e}"),
            None => None,
        };
        assert_eq!(over(Answer::Press(Ok(0))), Some(Raced::Pressed(true)));
        assert_eq!(over(Answer::Press(Ok(1))), Some(Raced::Pressed(false)));
        assert_eq!(
            settle(Answer::Press(Err("gone".into()))),
            Some(Err("gone".into()))
        );
        assert_eq!(
            over(Answer::Other(Ok(Some("58:0A:D4:AB:52:5B".into())))),
            Some(Raced::Other("58:0A:D4:AB:52:5B".into()))
        );
        // No other remote, or no discovery: the press wait goes on.
        assert_eq!(over(Answer::Other(Ok(None))), None);
        assert_eq!(over(Answer::Other(Err("Bluetooth is off".into()))), None);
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
