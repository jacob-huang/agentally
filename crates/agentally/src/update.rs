//! `agentally update`: find the latest GitHub release, ask, install it. Also the
//! shared setup and check scripts of an installed copy.
//!
//! Downloads go through `curl`; while the repository is private, through the
//! GitHub CLI and its login. The file is compared with the release's
//! SHA256SUMS: that catches a damaged download, not a tampered release, for
//! which the trust is GitHub and HTTPS.

use std::fmt;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

const REPO: &str = "jacob-huang/agentally";
const ONE_LINER: &str =
    "curl -fsSL https://raw.githubusercontent.com/jacob-huang/agentally/main/install.sh | sh";

/// `1.2.3`. Nothing else counts as a release, so the text is safe to show
/// and to put in file names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

impl Version {
    pub fn parse(s: &str) -> Option<Version> {
        let mut it = s.strip_prefix('v').unwrap_or(s).split('.').map(|p| {
            let digits = !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| p.parse().ok()).flatten()
        });
        let v = Version(it.next()??, it.next()??, it.next()??);
        it.next().is_none().then_some(v)
    }

    pub fn current() -> Version {
        Version::parse(env!("CARGO_PKG_VERSION")).expect("package version is x.y.z")
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

struct Release {
    version: Version,
    notes: String,
    /// Read with the GitHub CLI: the repository is not public.
    private: bool,
}

fn parse_release(json: &[u8], private: bool) -> Result<Release, String> {
    let v: Value = serde_json::from_slice(json).map_err(|e| format!("unreadable release: {e}"))?;
    let tag = v
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or("release without a tag")?;
    let version =
        Version::parse(tag).ok_or_else(|| format!("release tag {tag:?} is not a version"))?;
    // Shown in a terminal and in dialogs.
    let notes = v.get("body").and_then(Value::as_str).unwrap_or("");
    let notes = notes
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect::<String>();
    Ok(Release {
        version,
        notes: notes.trim().to_owned(),
        private,
    })
}

/// The GitHub CLI; a login agent's PATH lacks Homebrew's folder.
fn gh() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    std::env::split_paths(&path)
        .chain(
            [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/home/linuxbrew/.linuxbrew/bin",
                "/snap/bin",
            ]
            .map(PathBuf::from),
        )
        .chain([home.join(".local/bin")])
        .map(|d| d.join("gh"))
        .find(|p| p.is_file())
}

fn output(cmd: &mut Command) -> Result<Vec<u8>, String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {name}: {e}"))?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    let err = String::from_utf8_lossy(&out.stderr);
    Err(err.trim().lines().last().unwrap_or("failed").to_owned())
}

fn latest() -> Result<Release, String> {
    let path = format!("repos/{REPO}/releases/latest");
    let public = output(
        Command::new("curl")
            .args(["-fsS", "-m", "20"])
            .arg(format!("https://api.github.com/{path}")),
    );
    let public = match public {
        Ok(json) => return parse_release(&json, false),
        Err(e) => e,
    };
    let Some(gh) = gh() else {
        return Err(format!("cannot read the releases ({public}); while the repository is private this needs the GitHub CLI, logged in with `gh auth login`"));
    };
    match output(Command::new(&gh).args(["api", &path])) {
        Ok(json) => parse_release(&json, true),
        Err(e) => Err(format!("cannot read the releases ({e}); is `gh` logged in? Try `gh auth login` (on a Mac, not over SSH: the login is locked away there)")),
    }
}

/// How this copy was installed, if an update can replace it.
#[derive(Debug, PartialEq)]
enum Install {
    Deb,
    /// Agentally.app holding this program.
    App(PathBuf),
}

fn install_of(exe: &Path) -> Option<Install> {
    if exe == Path::new("/usr/bin/agentally") {
        return Some(Install::Deb);
    }
    let contents = exe
        .parent()
        .filter(|d| d.ends_with("Contents/MacOS"))?
        .parent()?;
    Some(Install::App(contents.parent()?.to_owned()))
}

fn installed() -> Result<Install, String> {
    let exe = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|e| e.to_string())?;
    install_of(&exe).ok_or_else(|| {
        format!(
            "{} was not installed from a release. To switch to one:\n  {ONE_LINER}",
            exe.display()
        )
    })
}

/// Run `setup.sh`, `check.sh` or `uninstall.sh` of the installed copy.
pub fn script(name: &str, args: &[String]) -> Result<(), String> {
    // The script has said what is wrong.
    match script_code(name, args)? {
        0 => Ok(()),
        code => std::process::exit(code),
    }
}

/// Runs a shipped script and returns its exit code.
pub fn script_code(name: &str, args: &[String]) -> Result<i32, String> {
    let dir = match installed()? {
        Install::Deb => PathBuf::from("/usr/share/agentally"),
        Install::App(app) => app.join("Contents/Resources"),
    };
    let status = Command::new(dir.join(name))
        .args(args)
        .status()
        .map_err(|e| format!("cannot run {name}: {e}"))?;
    Ok(status.code().unwrap_or(1))
}

/// `--check`, with `--json` for the daemon.
pub fn check(as_json: bool) -> Result<(), String> {
    let (r, current) = (latest()?, Version::current());
    let newer = r.version > current;
    if as_json {
        let v = json!({ "current": current.to_string(), "latest": r.version.to_string(), "newer": newer, "notes": r.notes });
        println!("{v}");
    } else if newer {
        println!(
            "agentally {} is available (you have {current}); install it with `agentally update`",
            r.version
        );
    } else {
        println!("agentally {current} is up to date");
    }
    Ok(())
}

/// `yes`: already confirmed. `notify`: report on the desktop (started by the
/// daemon after its dialog).
pub fn update(yes: bool, notify: bool) -> Result<(), String> {
    let result = run_update(yes);
    if notify {
        match &result {
            Ok(Some(v)) => desktop_notify(&format!("Updated to agentally {v}.")),
            Ok(None) => {}
            Err(e) => desktop_notify(&format!("The update failed: {e}")),
        }
    }
    result.map(|_| ())
}

fn run_update(yes: bool) -> Result<Option<Version>, String> {
    let install = installed()?;
    let (r, current) = (latest()?, Version::current());
    if r.version <= current {
        println!("agentally {current} is up to date");
        return Ok(None);
    }
    println!("agentally {} is available (you have {current}).", r.version);
    if !r.notes.is_empty() {
        println!("\n{}\n", r.notes);
    }
    if !yes {
        if !std::io::stdin().is_terminal() {
            return Err("not installed: run `agentally update` in a terminal, or add --yes".into());
        }
        print!("Install it now? [y/N] ");
        std::io::stdout().flush().ok();
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        if !matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            println!("Not installed.");
            return Ok(None);
        }
    }
    // Something else may have installed while the question waited (a
    // reinstall, another update): never put an older release over it.
    if let Some(now) = installed_version(&install) {
        if now >= r.version {
            println!("agentally {now} was installed in the meantime; nothing to do.");
            return Ok(None);
        }
    }
    let tmp = TempDir::new()?;
    let file = asset(&install, r.version);
    for f in [file.as_str(), "SHA256SUMS"] {
        download(&r, f, &tmp.0)?;
    }
    verify(&tmp.0, &file)?;
    match install {
        Install::Deb => install_deb(&tmp.0.join(&file))?,
        Install::App(_) => {
            output(
                Command::new("/usr/bin/tar")
                    .arg("-xzf")
                    .arg(tmp.0.join(&file))
                    .arg("-C")
                    .arg(&tmp.0),
            )?;
            run(&mut Command::new(
                tmp.0
                    .join("Agentally.app/Contents/Resources/install-app.sh"),
            ))?;
        }
    }
    println!("agentally {} is installed.", r.version);
    Ok(Some(r.version))
}

/// The installed copy's version as it is on disk now; this process may be
/// older.
fn installed_version(install: &Install) -> Option<Version> {
    let exe = match install {
        Install::Deb => PathBuf::from("/usr/bin/agentally"),
        Install::App(app) => app.join("Contents/MacOS/agentally"),
    };
    let out = Command::new(exe)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    // `agentally 0.3.17`
    Version::parse(
        String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .nth(1)?,
    )
}

fn asset(install: &Install, v: Version) -> String {
    match install {
        Install::Deb => format!(
            "agentally_{v}_{}.deb",
            if cfg!(target_arch = "aarch64") {
                "arm64"
            } else {
                "amd64"
            }
        ),
        Install::App(_) => format!("agentally-{v}-macos-arm64.tar.gz"),
    }
}

fn download(r: &Release, file: &str, dir: &Path) -> Result<(), String> {
    println!("downloading {file}");
    let tag = format!("v{}", r.version);
    let result = if r.private {
        let gh = gh().ok_or("the GitHub CLI is gone")?;
        output(
            Command::new(gh)
                .args(["release", "download", &tag, "-R", REPO, "-p", file, "-D"])
                .arg(dir),
        )
    } else {
        let url = format!("https://github.com/{REPO}/releases/download/{tag}/{file}");
        output(
            Command::new("curl")
                .args(["-fsSL", "-o"])
                .arg(dir.join(file))
                .arg(url),
        )
    };
    result
        .map(|_| ())
        .map_err(|e| format!("cannot download {file}: {e}"))
}

/// The line of `sums` for `file`: 64 hex digits, two spaces, the name.
fn listed_sum<'a>(sums: &'a str, file: &str) -> Option<&'a str> {
    sums.lines().find_map(|l| {
        let (sum, name) = l.split_once("  ")?;
        (name == file && sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()))
            .then_some(sum)
    })
}

fn verify(dir: &Path, file: &str) -> Result<(), String> {
    let sums = std::fs::read_to_string(dir.join("SHA256SUMS")).map_err(|e| e.to_string())?;
    let want = listed_sum(&sums, file).ok_or_else(|| format!("{file} is not in SHA256SUMS"))?;
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = Command::new("/usr/bin/shasum");
        c.args(["-a", "256"]);
        c
    } else {
        Command::new("sha256sum")
    };
    let out = output(cmd.arg(dir.join(file)))?;
    let got = String::from_utf8_lossy(&out);
    if got
        .split_whitespace()
        .next()
        .is_some_and(|g| g.eq_ignore_ascii_case(want))
    {
        return Ok(());
    }
    Err(format!(
        "{file} does not match its checksum; nothing installed"
    ))
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let status = cmd
        .status()
        .map_err(|e| format!("cannot run {name}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{name} failed ({status})"))
    }
}

/// apt as root: sudo in a terminal, else a password dialog. The package
/// restarts the running daemons itself.
fn install_deb(deb: &Path) -> Result<(), String> {
    let mut cmd = Command::new(if std::io::stdin().is_terminal() {
        "sudo"
    } else {
        "pkexec"
    });
    cmd.args([
        "/usr/bin/env",
        "DEBIAN_FRONTEND=noninteractive",
        "/usr/bin/apt-get",
        "install",
        "-qq",
        "-o",
        "Dpkg::Use-Pty=0",
    ])
    .arg(deb);
    let name = cmd.get_program().to_string_lossy().into_owned();
    let status = cmd
        .status()
        .map_err(|e| format!("cannot run {name}: {e}"))?;
    match status.code() {
        Some(0) => Ok(()),
        // pkexec: dialog dismissed, or not authorised.
        Some(126 | 127) if name == "pkexec" => Err("no password given; nothing installed".into()),
        _ => Err(format!("apt-get failed ({status}); see `journalctl --user -u agentally-update`, or run `agentally update` in a terminal")),
    }
}

pub(crate) fn desktop_notify(text: &str) {
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = Command::new("/usr/bin/osascript");
        // The text is an argument, never part of the script.
        c.args([
            "-e",
            "on run argv",
            "-e",
            "display notification (item 1 of argv) with title \"agentally\"",
            "-e",
            "end run",
        ]);
        c
    } else {
        let mut c = Command::new("notify-send");
        c.args(["-a", "agentally", "agentally"]);
        c
    };
    let _ = output(cmd.arg(text));
}

/// Removed when dropped. Readable by others: apt drops its privileges to read
/// the package. Only we can write to it.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<TempDir, String> {
        let out = output(
            Command::new("mktemp")
                .arg("-d")
                .arg(std::env::temp_dir().join("agentally-update.XXXXXXXX")),
        )?;
        let dir = PathBuf::from(String::from_utf8_lossy(&out).trim());
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
        Ok(TempDir(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number_and_reject_anything_else() {
        let v = |s| Version::parse(s);
        assert!(v("v0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert_eq!(v("v0.2.0"), v("0.2.0"));
        for bad in [
            "",
            "1.2",
            "1.2.3.4",
            "1.2.3-rc1",
            "1.+2.3",
            "v1.2.x",
            "1..3",
            "../../x",
        ] {
            assert_eq!(v(bad), None, "{bad}");
        }
        assert_eq!(Version::current().to_string(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn release_json() {
        let r = parse_release(
            br#"{"tag_name":"v0.3.1","body":"Fixes\r\n- a\u001b[2J\n","assets":[]}"#,
            true,
        )
        .unwrap();
        assert_eq!(
            (r.version.to_string().as_str(), r.notes.as_str()),
            ("0.3.1", "Fixes\n- a[2J")
        );
        assert!(parse_release(br#"{"tag_name":"nightly"}"#, false).is_err());
        assert!(parse_release(br#"{"message":"Not Found"}"#, false).is_err());
    }

    #[test]
    fn only_installed_copies_update() {
        assert_eq!(
            install_of(Path::new("/usr/bin/agentally")),
            Some(Install::Deb)
        );
        assert_eq!(
            install_of(Path::new(
                "/Users/a/Applications/Agentally.app/Contents/MacOS/agentally"
            )),
            Some(Install::App("/Users/a/Applications/Agentally.app".into()))
        );
        assert_eq!(
            install_of(Path::new("/home/a/agentally/target/release/agentally")),
            None
        );
    }

    #[test]
    fn the_version_on_disk_is_read_from_the_installed_command() {
        let d = TempDir::new().unwrap();
        let macos = d.0.join("Agentally.app/Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let exe = macos.join("agentally");
        std::fs::write(&exe, "#!/bin/sh\necho agentally 0.9.1\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = Install::App(d.0.join("Agentally.app"));
        assert_eq!(installed_version(&app), Version::parse("0.9.1"));
        std::fs::remove_file(&exe).unwrap();
        assert_eq!(installed_version(&app), None);
    }

    #[test]
    fn checksum_lines() {
        let sum = "a".repeat(64);
        let sums = format!(
            "{}  other.deb\n{sum}  agentally_0.2.0_amd64.deb\nshort  x\n",
            "b".repeat(64)
        );
        assert_eq!(
            listed_sum(&sums, "agentally_0.2.0_amd64.deb"),
            Some(sum.as_str())
        );
        assert_eq!(listed_sum(&sums, "agentally_0.2.0"), None);
        assert_eq!(listed_sum(&sums, "x"), None);
    }

    #[test]
    fn a_wrong_file_is_refused() {
        let d = TempDir::new().unwrap();
        std::fs::write(d.0.join("f"), "hello\n").unwrap();
        let sums = |s: &str| std::fs::write(d.0.join("SHA256SUMS"), format!("{s}  f\n")).unwrap();
        sums("5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03");
        verify(&d.0, "f").unwrap();
        sums(&"0".repeat(64));
        assert!(verify(&d.0, "f").is_err());
        assert!(verify(&d.0, "g").is_err());
    }
}
