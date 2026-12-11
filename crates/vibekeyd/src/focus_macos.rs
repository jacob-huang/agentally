//! Reports the frontmost application for per-application profiles on macOS
//! (the GNOME Shell extension's job on Linux). Uses `lsappinfo`, which needs no
//! permission, once a second and only while the config has profiles. Reads the
//! bundle id and the application's name, never window titles.

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::hub::Hub;

const EVERY: Duration = Duration::from_secs(1);

pub fn spawn(hub: Arc<Hub>) {
    thread::spawn(move || {
        let mut last: Option<String> = None;
        loop {
            thread::sleep(EVERY);
            if hub.config().profile_names().next().is_none() {
                last = None;
                continue;
            }
            let Some(asn) = lsappinfo(&["front"])
                .map(|s| s.trim().to_owned())
                .filter(|s| s.starts_with("ASN:"))
            else {
                continue;
            };
            if last.as_deref() == Some(&asn) {
                continue;
            }
            let Some(info) = lsappinfo(&["info", "-only", "bundleid", &asn]) else {
                continue;
            };
            let (id, name) = parse(&info);
            if let Some(app) = id.clone().or_else(|| name.clone()) {
                hub.set_focus(&app, &name.into_iter().collect::<Vec<_>>());
                last = Some(asn);
            }
        }
    });
}

fn lsappinfo(args: &[&str]) -> Option<String> {
    let out = Command::new("/usr/bin/lsappinfo")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Bundle id and name from `lsappinfo info`:
///
/// ```text
/// "Orca" ASN:0x0-0x4de0ddc: (in front)
///     bundleID="com.stablyai.orca"
/// ```
fn parse(info: &str) -> (Option<String>, Option<String>) {
    let quoted = |s: &str| {
        Some(s.strip_prefix('"')?.split_once('"')?.0.to_owned()).filter(|v| !v.is_empty())
    };
    let name = info.lines().next().and_then(|l| quoted(l.trim()));
    let id = info
        .lines()
        .find_map(|l| quoted(l.trim().strip_prefix("bundleID=")?));
    (id, name)
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn reads_lsappinfo_output() {
        let s = |x: &str| Some(x.to_owned());
        assert_eq!(
            parse("\"Orca\" ASN:0x0-0x4de0ddc: (in front) \n    bundleID=\"com.stablyai.orca\"\n    bundle path=[ NULL ] \n"),
            (s("com.stablyai.orca"), s("Orca"))
        );
        assert_eq!(
            parse("\"prog\" ASN:0x0-0x1: \n    bundleID=[ NULL ] \n"),
            (None, s("prog"))
        );
        assert_eq!(parse(""), (None, None));
    }
}
