//! Log lines on stderr. Under systemd the journal stamps each line itself.
//! Elsewhere (launchd on macOS writes stderr to a plain file) each line starts
//! with the local time, so a log can be lined up with what happened on the
//! other computers the receiver visited.

use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::OnceLock;

/// Like `eprintln!`, with the local time in front unless stderr is the journal.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        $crate::logline::line(format_args!($($arg)*))
    };
}

/// Writes one line in a single write, so lines from threads never interleave.
pub fn line(args: std::fmt::Arguments) {
    let mut s = String::new();
    if stamped() {
        s.push_str(&now());
        s.push(' ');
    }
    let _ = s.write_fmt(args);
    s.push('\n');
    let _ = std::io::stderr().lock().write_all(s.as_bytes());
}

fn stamped() -> bool {
    static STAMPED: OnceLock<bool> = OnceLock::new();
    *STAMPED.get_or_init(|| !stderr_is_journal())
}

/// systemd sets `JOURNAL_STREAM=<dev>:<inode>` for the stream it connects to
/// stderr; a child whose stderr was redirected keeps the variable, so compare.
fn stderr_is_journal() -> bool {
    let Ok(v) = std::env::var("JOURNAL_STREAM") else {
        return false;
    };
    let Some((dev, ino)) = v.split_once(':') else {
        return false;
    };
    let (Ok(dev), Ok(ino)) = (dev.parse::<u64>(), ino.parse::<u64>()) else {
        return false;
    };
    // SAFETY: fstat only writes into the zeroed struct we pass.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(2, &mut st) } != 0 {
        return false;
    }
    #[allow(clippy::unnecessary_cast)]
    let same = st.st_dev as u64 == dev && st.st_ino as u64 == ino;
    same
}

/// Local time as `2026-12-12 10:31:05`.
fn now() -> String {
    // SAFETY: time and localtime_r only write into the values we pass.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let t = unsafe { libc::time(std::ptr::null_mut()) };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return format!("@{t}");
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_shape() {
        let s = now();
        assert_eq!(s.len(), 19, "{s}");
        assert_eq!(&s[4..5], "-");
        assert_eq!(&s[10..11], " ");
        assert_eq!(&s[13..14], ":");
    }
}
