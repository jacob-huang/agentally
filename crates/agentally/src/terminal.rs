//! Open a program in a new terminal window, in a given folder: the coding
//! agent for "Configure with …" and "Fix with …", and the settings for
//! "Show settings…". Typed in a terminal, the agent runs there instead.
//!
//! Arguments stay arguments: on Linux they reach the program through `"$@"`
//! of a fixed shell script, never parsed; on macOS, where Terminal only takes
//! a command line, each is quoted.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// `cd DIR && exec PROGRAM ARGS…`, with DIR as `$0` and the rest as `$@`.
const SCRIPT: &str = r#"cd "$0" || exit 1; exec "$@""#;

/// What runs in the terminal. `login`: through the user's login shell, so
/// the PATH set up in their profile applies (agents installed with npm need
/// it to find node).
pub struct Run {
    pub dir: PathBuf,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub login: bool,
}

/// The command the terminal runs (Linux).
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn wrapped(run: &Run, shell: Option<&str>) -> Vec<String> {
    // Shells that take `-l -i -c SCRIPT ARG0 ARGS…` like sh.
    let posix = shell.filter(|s| {
        matches!(
            Path::new(s).file_name().and_then(|n| n.to_str()),
            Some("bash" | "zsh" | "sh" | "dash" | "ksh")
        )
    });
    let mut v: Vec<String> = match (run.login, posix) {
        (true, Some(sh)) => vec![sh.into(), "-l".into(), "-i".into(), "-c".into()],
        _ => vec!["/bin/sh".into(), "-c".into()],
    };
    v.push(SCRIPT.into());
    v.push(run.dir.to_string_lossy().into_owned());
    v.push(run.program.to_string_lossy().into_owned());
    v.extend(run.args.iter().cloned());
    v
}

/// Single-quoted for a POSIX shell.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Terminals to try, with the arguments that come before the command.
#[cfg(target_os = "linux")]
fn terminals() -> Vec<(String, Vec<&'static str>)> {
    let mut v: Vec<(String, Vec<&'static str>)> = vec![("xdg-terminal-exec".into(), vec![])];
    if let Ok(t) = std::env::var("TERMINAL") {
        if !t.is_empty() && !t.contains(char::is_whitespace) {
            v.push((t, vec!["-e"]));
        }
    }
    for (t, before) in [
        ("x-terminal-emulator", vec!["-e"]),
        ("ptyxis", vec!["--"]),
        ("gnome-terminal", vec!["--"]),
        ("kgx", vec!["--"]),
        ("konsole", vec!["-e"]),
        ("xfce4-terminal", vec!["-x"]),
        ("mate-terminal", vec!["-x"]),
        ("tilix", vec!["-e"]),
        ("kitty", vec![]),
        ("alacritty", vec!["-e"]),
        ("foot", vec![]),
        ("wezterm", vec!["start", "--"]),
        ("ghostty", vec!["-e"]),
        ("xterm", vec!["-e"]),
    ] {
        v.push((t.into(), before));
    }
    v
}

/// Typed in a terminal (not started from a menu): the agent can run right
/// there instead of in a new window.
pub fn typed_in_one() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// Run it in this terminal, in its folder, and wait for it.
pub fn here(run: &Run) -> Result<(), String> {
    let status = Command::new(&run.program)
        .args(&run.args)
        .current_dir(&run.dir)
        .status()
        .map_err(|e| format!("{}: {e}", run.program.display()))?;
    match status.code() {
        Some(0) | None => Ok(()),
        Some(c) => Err(format!("{} exited with {c}", run.program.display())),
    }
}

#[cfg(target_os = "linux")]
fn on_path(name: &str) -> bool {
    let p = Path::new(name);
    if p.is_absolute() {
        return p.is_file();
    }
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(name).is_file()))
}

#[cfg(target_os = "linux")]
pub fn open(run: &Run) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let shell = std::env::var("SHELL").ok();
    let cmd = wrapped(run, shell.as_deref());
    for (term, before) in terminals().into_iter().filter(|(t, _)| on_path(t)) {
        let spawned = Command::new(&term)
            .args(&before)
            .args(&cmd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // Not ended with the terminal or menu that started it.
            .process_group(0)
            .spawn();
        if spawned.is_ok() {
            return Ok(());
        }
    }
    Err("no terminal found: install one, or set TERMINAL".into())
}

#[cfg(target_os = "macos")]
pub fn open(run: &Run) -> Result<(), String> {
    // Terminal's shell is a login shell already.
    let line = std::iter::once(format!("cd {} &&", quote(&run.dir.to_string_lossy())))
        .chain(std::iter::once(format!(
            "exec {}",
            quote(&run.program.to_string_lossy())
        )))
        .chain(run.args.iter().map(|a| quote(a)))
        .collect::<Vec<_>>()
        .join(" ");
    let status = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "tell application \"Terminal\"",
            "-e",
            "activate",
            "-e",
            "do script (item 1 of argv)",
            "-e",
            "end tell",
            "-e",
            "end run",
        ])
        // The command line is an argument, never part of the script.
        .arg(line)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .map_err(|e| format!("cannot run osascript: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("Terminal did not open (is agentally allowed to control it?)".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(login: bool) -> Run {
        Run {
            dir: "/home/a/.config/agentally".into(),
            program: "/home/a/.local/bin/claude".into(),
            args: vec!["it's \"$HOME\"; rm -rf ~".into()],
            login,
        }
    }

    #[test]
    fn arguments_are_passed_not_parsed() {
        let v = wrapped(&run(true), Some("/bin/bash"));
        assert_eq!(&v[..4], ["/bin/bash", "-l", "-i", "-c"]);
        assert_eq!(v[4], SCRIPT);
        assert_eq!(
            v[5..],
            [
                "/home/a/.config/agentally",
                "/home/a/.local/bin/claude",
                "it's \"$HOME\"; rm -rf ~"
            ]
        );
        // fish and others: plain sh, no login PATH.
        assert_eq!(wrapped(&run(true), Some("/usr/bin/fish"))[0], "/bin/sh");
        assert_eq!(wrapped(&run(false), Some("/bin/zsh"))[0], "/bin/sh");
    }

    #[test]
    fn the_script_runs_the_program_in_the_folder() {
        let dir = std::env::temp_dir();
        let out = Command::new("/bin/sh")
            .args(["-c", SCRIPT])
            .arg(&dir)
            .args(["/bin/sh", "-c", "pwd; printf '%s\\n' \"$1\"", "x", "a b'c"])
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let mut lines = text.lines();
        assert_eq!(
            Path::new(lines.next().unwrap()).canonicalize().unwrap(),
            dir.canonicalize().unwrap()
        );
        assert_eq!(lines.next(), Some("a b'c"));
    }

    #[test]
    fn quoting_survives_the_shell() {
        let s = "it's \"$HOME\"; rm -rf ~";
        let out = Command::new("/bin/sh")
            .args(["-c", &format!("printf '%s' {}", quote(s))])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(out.stdout).unwrap(), s);
    }
}
