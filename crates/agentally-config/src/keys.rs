//! Key names → Linux evdev key codes (`linux/input-event-codes.h`), and
//! characters → keys for a US layout.

/// A shortcut: modifiers held while `key` is pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Combo {
    pub mods: Vec<u16>,
    pub key: u16,
}

/// `Ctrl+Shift+T`, `Return`, `Super+E` (`Cmd+E` on macOS): what
/// [`parse_combo`] reads back.
impl std::fmt::Display for Combo {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        for m in &self.mods {
            let name = match *m {
                KEY_LEFTCTRL => "Ctrl",
                KEY_LEFTSHIFT => "Shift",
                KEY_LEFTALT => "Alt",
                KEY_RIGHTALT => "AltGr",
                KEY_LEFTMETA if cfg!(target_os = "macos") => "Cmd",
                KEY_LEFTMETA => "Super",
                _ => "?",
            };
            write!(f, "{name}+")?;
        }
        f.write_str(&key_name(self.key))
    }
}

/// A key code's name as people write it: `A`, `5`, `F11`, `Return`.
pub fn key_name(code: u16) -> String {
    if let Some(i) = LETTERS.iter().position(|&c| c == code) {
        return char::from(b'A' + i as u8).to_string();
    }
    if let Some(i) = DIGITS.iter().position(|&c| c == code) {
        return i.to_string();
    }
    if let Some(n) = (1..=24).find(|&n| function_key(n) == Some(code)) {
        return format!("F{n}");
    }
    // Names of more than one word.
    for (code_of, name) in [
        (104, "PageUp"),
        (109, "PageDown"),
        (58, "CapsLock"),
        (114, "VolumeDown"),
        (115, "VolumeUp"),
        (164, "PlayPause"),
        (248, "MicMute"),
        (26, "BracketLeft"),
        (27, "BracketRight"),
    ] {
        if code == code_of {
            return name.into();
        }
    }
    // The first name in the table is the usual one (escape, not esc).
    match NAMED.iter().find(|(_, c)| *c == code) {
        Some((n, _)) => {
            let mut cs = n.chars();
            cs.next()
                .map(|c| c.to_ascii_uppercase().to_string() + cs.as_str())
                .unwrap_or_default()
        }
        None => format!("key {code}"),
    }
}

pub const KEY_LEFTCTRL: u16 = 29;
pub const KEY_LEFTSHIFT: u16 = 42;
pub const KEY_LEFTALT: u16 = 56;
pub const KEY_RIGHTALT: u16 = 100;
pub const KEY_LEFTMETA: u16 = 125;
pub const KEY_ENTER: u16 = 28;
pub const KEY_TAB: u16 = 15;
pub const KEY_SPACE: u16 = 57;

const LETTERS: [u16; 26] = [
    30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45,
    21, 44,
];
const DIGITS: [u16; 10] = [11, 2, 3, 4, 5, 6, 7, 8, 9, 10];

const NAMED: &[(&str, u16)] = &[
    ("escape", 1),
    ("esc", 1),
    ("minus", 12),
    ("equal", 13),
    ("backspace", 14),
    ("tab", 15),
    ("bracketleft", 26),
    ("bracketright", 27),
    ("return", 28),
    ("enter", 28),
    ("semicolon", 39),
    ("apostrophe", 40),
    ("grave", 41),
    ("backslash", 43),
    ("comma", 51),
    ("period", 52),
    ("slash", 53),
    ("space", 57),
    ("capslock", 58),
    ("print", 99),
    ("home", 102),
    ("up", 103),
    ("pageup", 104),
    ("left", 105),
    ("right", 106),
    ("end", 107),
    ("down", 108),
    ("pagedown", 109),
    ("insert", 110),
    ("delete", 111),
    ("mute", 113),
    ("volumedown", 114),
    ("volumeup", 115),
    ("pause", 119),
    ("menu", 127),
    ("next", 163),
    ("playpause", 164),
    ("previous", 165),
    ("stop", 166),
    ("micmute", 248),
];

const MODIFIERS: &[(&str, u16)] = &[
    ("ctrl", KEY_LEFTCTRL),
    ("control", KEY_LEFTCTRL),
    ("shift", KEY_LEFTSHIFT),
    ("alt", KEY_LEFTALT),
    ("altgr", KEY_RIGHTALT),
    ("super", KEY_LEFTMETA),
    ("meta", KEY_LEFTMETA),
    ("win", KEY_LEFTMETA),
    ("cmd", KEY_LEFTMETA),
];

/// Every key code a shortcut or text can produce (for the uinput device).
pub fn all_codes() -> Vec<u16> {
    let mut v: Vec<u16> = LETTERS.iter().chain(DIGITS.iter()).copied().collect();
    v.extend(NAMED.iter().map(|(_, c)| *c));
    v.extend(MODIFIERS.iter().map(|(_, c)| *c));
    v.extend((1..=24).filter_map(function_key));
    v.sort_unstable();
    v.dedup();
    v
}

fn function_key(n: u16) -> Option<u16> {
    match n {
        1..=10 => Some(58 + n),
        11 => Some(87),
        12 => Some(88),
        13..=24 => Some(170 + n),
        _ => None,
    }
}

pub fn key_code(name: &str) -> Option<u16> {
    let lower = name.to_ascii_lowercase();
    let mut chars = lower.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_lowercase() {
            return Some(LETTERS[(c as u8 - b'a') as usize]);
        }
        if c.is_ascii_digit() {
            return Some(DIGITS[(c as u8 - b'0') as usize]);
        }
    }
    if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        return function_key(n);
    }
    NAMED.iter().find(|(n, _)| *n == lower).map(|(_, c)| *c)
}

/// `"ctrl+shift+t"`, `"Return"`, `"super+e"`.
pub fn parse_combo(s: &str) -> Result<Combo, String> {
    let parts: Vec<&str> = s.split('+').map(str::trim).collect();
    if parts.iter().any(|p| p.is_empty()) {
        return Err(format!("bad shortcut {s:?}"));
    }
    let (last, mods) = parts
        .split_last()
        .ok_or_else(|| format!("empty shortcut {s:?}"))?;
    let mut out = Vec::new();
    for m in mods {
        let lower = m.to_ascii_lowercase();
        let code = MODIFIERS
            .iter()
            .find(|(n, _)| *n == lower)
            .map(|(_, c)| *c)
            .ok_or_else(|| format!("unknown modifier {m:?} in {s:?}"))?;
        out.push(code);
    }
    let lower = last.to_ascii_lowercase();
    // A lone modifier is a valid key (e.g. hold = "ctrl").
    let key = key_code(last)
        .or_else(|| MODIFIERS.iter().find(|(n, _)| *n == lower).map(|(_, c)| *c))
        .ok_or_else(|| format!("unknown key {last:?} in {s:?}"))?;
    Ok(Combo { mods: out, key })
}

/// Key and whether shift is needed, for a US layout.
pub fn char_key(c: char) -> Option<(u16, bool)> {
    const SHIFTED_DIGITS: &str = ")!@#$%^&*(";
    const PUNCT: &[(char, char, u16)] = &[
        ('-', '_', 12),
        ('=', '+', 13),
        ('[', '{', 26),
        (']', '}', 27),
        (';', ':', 39),
        ('\'', '"', 40),
        ('`', '~', 41),
        ('\\', '|', 43),
        (',', '<', 51),
        ('.', '>', 52),
        ('/', '?', 53),
    ];
    match c {
        'a'..='z' => Some((LETTERS[(c as u8 - b'a') as usize], false)),
        'A'..='Z' => Some((LETTERS[(c as u8 - b'A') as usize], true)),
        '0'..='9' => Some((DIGITS[(c as u8 - b'0') as usize], false)),
        ' ' => Some((KEY_SPACE, false)),
        '\n' => Some((KEY_ENTER, false)),
        '\t' => Some((KEY_TAB, false)),
        _ => {
            if let Some(i) = SHIFTED_DIGITS.find(c) {
                return Some((DIGITS[i], true));
            }
            PUNCT.iter().find_map(|(plain, shifted, code)| {
                if c == *plain {
                    Some((*code, false))
                } else if c == *shifted {
                    Some((*code, true))
                } else {
                    None
                }
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_read_back_as_written() {
        for s in [
            "Ctrl+Shift+T",
            "Return",
            "Escape",
            "Alt+F4",
            "Ctrl+5",
            "Space",
            "PageDown",
            "volumeup",
        ] {
            let c = parse_combo(s).unwrap();
            assert_eq!(parse_combo(&c.to_string()).unwrap(), c, "{s}");
        }
        assert_eq!(
            parse_combo("ctrl+shift+t").unwrap().to_string(),
            "Ctrl+Shift+T"
        );
        assert_eq!(parse_combo("esc").unwrap().to_string(), "Escape");
        assert_eq!(parse_combo("enter").unwrap().to_string(), "Return");
        let sup = parse_combo("super+e").unwrap().to_string();
        assert!(sup == "Super+E" || sup == "Cmd+E");
    }

    #[test]
    fn parses_shortcuts() {
        assert_eq!(
            parse_combo("Return").unwrap(),
            Combo {
                mods: vec![],
                key: 28
            }
        );
        assert_eq!(
            parse_combo("ctrl+shift+t").unwrap(),
            Combo {
                mods: vec![29, 42],
                key: 20
            }
        );
        assert_eq!(parse_combo("super+e").unwrap().key, 18);
        assert_eq!(parse_combo("F13").unwrap().key, 183);
        assert_eq!(parse_combo("F12").unwrap().key, 88);
        assert_eq!(parse_combo("PageDown").unwrap().key, 109);
        assert_eq!(parse_combo("ctrl").unwrap().key, KEY_LEFTCTRL);
        assert!(parse_combo("hyper+x").is_err());
        assert!(parse_combo("ctrl+").is_err());
        assert!(parse_combo("F25").is_err());
    }

    #[test]
    fn maps_text() {
        assert_eq!(char_key('A'), Some((30, true)));
        assert_eq!(char_key('!'), Some((2, true)));
        assert_eq!(char_key('?'), Some((53, true)));
        assert_eq!(char_key('\n'), Some((28, false)));
        assert_eq!(char_key('é'), None);
    }
}
