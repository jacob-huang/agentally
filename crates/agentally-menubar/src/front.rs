//! Bringing an agent that is not in Orca to the front: the app comes from
//! its processes; in Terminal and iTerm2 an AppleScript also picks the tab
//! on its terminal (macOS asks once to let Agentally control that app).

/// AppleScript that selects the tab on `tty` in a terminal app and brings
/// its window to the front, for the apps that can do it. `None` for other
/// apps, or a terminal name that is not a plain device path.
pub fn tab_script(bundle_id: &str, tty: &str) -> Option<String> {
    let name = tty.strip_prefix("/dev/")?;
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '/') {
        return None;
    }
    match bundle_id {
        "com.apple.Terminal" => Some(format!(
            r#"tell application id "com.apple.Terminal"
    repeat with w in windows
        repeat with t in tabs of w
            if tty of t is "{tty}" then
                set selected of t to true
                set index of w to 1
            end if
        end repeat
    end repeat
    activate
end tell"#
        )),
        "com.googlecode.iterm2" => Some(format!(
            r#"tell application id "com.googlecode.iterm2"
    repeat with w in windows
        repeat with t in tabs of w
            repeat with s in sessions of t
                if tty of s is "{tty}" then
                    select w
                    tell t to select
                    tell s to select
                end if
            end repeat
        end repeat
    end repeat
    activate
end tell"#
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_only_for_terminals_that_have_tabs_by_tty() {
        let s = tab_script("com.apple.Terminal", "/dev/ttys003").unwrap();
        assert!(s.contains(r#"if tty of t is "/dev/ttys003""#));
        assert!(tab_script("com.googlecode.iterm2", "/dev/ttys012").is_some());
        assert_eq!(tab_script("com.microsoft.VSCode", "/dev/ttys003"), None);
    }

    #[test]
    fn odd_terminal_names_are_refused() {
        assert_eq!(
            tab_script("com.apple.Terminal", "/dev/ttys0\" & do shell script \"x"),
            None
        );
        assert_eq!(tab_script("com.apple.Terminal", "ttys003"), None);
    }
}
