//! `agentally device setup <id>`: pair the device if it needs it, make it
//! the active one, and mark it set up on its first press. The AU05 gets
//! `agentally setup`.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use agentally_api::devices::{self, DeviceKind};
use agentally_api::{Message, Request, Status};

use crate::presstest;
use crate::terminal::{self, Run};

/// How to put the remote in pairing mode.
const PAIRING: &str = "Put the Siri Remote in pairing mode: hold Back (‹) + Volume Up for about \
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

/// `device setup <id> --window`: setup in its own terminal window.
pub fn window(path: &Path, id: &str) -> Result<(), String> {
    let id = id.trim().to_ascii_lowercase();
    devices::find(&id).ok_or_else(|| devices::unknown_device(&id))?;
    let mut args = setup_args(&id);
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

/// The choice to go back to when setup fails: what was active before.
fn previous_choice(status: &Status) -> Option<String> {
    let d = status.device.as_ref()?;
    Some(if d.automatic {
        "auto".into()
    } else {
        d.id.clone()
    })
}

fn status(path: &PathBuf) -> Result<Status, String> {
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
    if !present(&before, kind.id) && kind.id == devices::SIRI_REMOTE.id {
        pair()?;
    }

    // Active now; set up on its first press.
    let (s, mut r) = crate::connect(
        path,
        &Request::SetUpDevice {
            device: kind.id.into(),
        },
    )?;
    // agentallyd answers once it has switched, within 15 s.
    s.set_read_timeout(Some(Duration::from_secs(20))).ok();
    match crate::read_msg(&mut r)?.1 {
        Message::Ok => {}
        Message::Error { message } => return Err(message),
        other => {
            return Err(format!(
                "unexpected reply {other:?} (is agentallyd older than this agentally?)"
            ))
        }
    }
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

    println!("Press any button on the {}.", kind.name);
    let pressed = presstest::wait_for(path, kind.id, PRESS_SECONDS)? == 0;
    let after = status(path).ok();
    // A press before the wait began (one that woke it) set it up as well.
    let marked = !set_up(&before, kind.id) && after.as_ref().is_some_and(|s| set_up(s, kind.id));
    if pressed || marked {
        println!("{} set up; agentally drives it now.", kind.name);
        return Ok(());
    }
    // Why, if the driver knows and has not said so above.
    if let Some(e) = after.and_then(|s| s.device_error) {
        if now.device_error.as_ref() != Some(&e) {
            println!("{e}");
        }
    }
    if let Some(choice) = previous_choice(&before) {
        match crate::simple(path, &Request::UseDevice { device: choice }) {
            Ok(Message::Ok) => {}
            Ok(Message::Error { message }) => {
                println!("Could not go back to the device before: {message}")
            }
            Ok(other) => println!("Could not go back to the device before: {other:?}"),
            Err(e) => println!("Could not go back to the device before: {e}"),
        }
    }
    Err(format!(
        "no press seen from the {}; the device is not set up",
        kind.name
    ))
}

#[cfg(target_os = "linux")]
fn pair() -> Result<(), String> {
    if crate::pair_linux::paired()? {
        println!("The Siri Remote is paired but not connected: press any button on it.");
    } else {
        println!("{PAIRING}");
    }
    crate::pair_linux::pair(Duration::from_secs(PAIR_SECONDS))
}

/// The CoreBluetooth helper in the app, next to this program.
#[cfg(target_os = "macos")]
fn pair() -> Result<(), String> {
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
        Some(0) => Ok(()),
        Some(2) => Err(
            "allow Bluetooth for Terminal (or Agentally) in System Settings > Privacy & \
             Security > Bluetooth, then run this again"
                .into(),
        ),
        Some(3) => Err("Bluetooth is off: turn it on, then run this again".into()),
        Some(1) => Err(format!(
            "no Siri Remote in pairing mode came close enough within {PAIR_SECONDS} s; hold \
             Back (‹) + Volume Up for about 5 seconds, close to the computer, and run this again"
        )),
        _ => Err(format!("{} failed ({status})", helper.display())),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn pair() -> Result<(), String> {
    Err("pairing the Siri Remote works on Linux and macOS only".into())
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

    #[test]
    fn a_failed_setup_goes_back_to_the_previous_choice() {
        let info = |automatic| DeviceInfo {
            id: "au05".into(),
            name: "Ulanzi AU05".into(),
            short: "Keypad".into(),
            controls: vec![],
            lights: true,
            battery: true,
            settings: true,
            automatic,
        };
        let mut s = Status {
            device: Some(info(true)),
            ..Default::default()
        };
        assert_eq!(previous_choice(&s).as_deref(), Some("auto"));
        s.device = Some(info(false));
        assert_eq!(previous_choice(&s).as_deref(), Some("au05"));
        s.device = None;
        assert_eq!(previous_choice(&s), None);
    }
}
