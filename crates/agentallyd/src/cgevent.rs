//! Keyboard and wheel events on macOS through Quartz (CGEvent). Same interface
//! as the Linux `uinput.rs`: callers pass evdev key codes, translated here to
//! macOS virtual key codes, or for volume, mute and media keys to the
//! system-defined events the Mac's own keys send.
//!
//! Posting events needs the Accessibility permission; without it macOS drops
//! them silently, so `open` checks first and asks once per run.

use std::ffi::c_void;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::Duration;

use agentally_config::keys::{
    KEY_LEFTALT, KEY_LEFTCTRL, KEY_LEFTMETA, KEY_LEFTSHIFT, KEY_RIGHTALT,
};
use objc2::rc::{autoreleasepool, Retained};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_foundation::NSPoint;

/// Shown when key actions cannot run.
pub const OPEN_HINT: &str = "cannot post key events";
pub const PERMISSION_HINT: &str = "in System Settings > Privacy & Security, allow Agentally under Accessibility (macOS 27: Device Control and Data Access)";

type Ref = *const c_void;

const SOURCE_HID_STATE: i32 = 1;
const TAP_HID: u32 = 0;
const SCROLL_UNIT_LINE: u32 = 1;

const FLAG_SHIFT: u64 = 0x2_0000;
const FLAG_CONTROL: u64 = 0x4_0000;
const FLAG_OPTION: u64 = 0x8_0000;
const FLAG_COMMAND: u64 = 0x10_0000;
const FLAG_KEYPAD: u64 = 0x20_0000;
const FLAG_FN: u64 = 0x80_0000;

/// `NX_SUBTYPE_AUX_CONTROL_BUTTONS`.
const SUBTYPE_AUX_CONTROL_BUTTONS: i16 = 8;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CGPreflightPostEventAccess() -> bool;
    fn CGRequestPostEventAccess() -> bool;
    fn CGEventSourceCreate(state: i32) -> Ref;
    fn CGEventCreateKeyboardEvent(source: Ref, key: u16, down: bool) -> Ref;
    fn CGEventCreateScrollWheelEvent2(
        source: Ref,
        unit: u32,
        count: u32,
        w1: i32,
        w2: i32,
        w3: i32,
    ) -> Ref;
    fn CGEventSetFlags(event: Ref, flags: u64);
    fn CGEventPost(tap: u32, event: Ref);
    fn AXIsProcessTrusted() -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: Ref);
}

/// Set when the daemon stops only to be started again by launchd.
pub static RESTART: AtomicBool = AtomicBool::new(false);

/// Whether this process may post events. macOS can keep answering with what was
/// true when the process started.
pub fn allowed() -> bool {
    // SAFETY: plain C calls without arguments.
    unsafe { CGPreflightPostEventAccess() || AXIsProcessTrusted() }
}

/// The same for a process started now (`agentallyd --check-access`).
fn allowed_if_restarted() -> bool {
    std::env::current_exe()
        .and_then(|exe| {
            std::process::Command::new(exe)
                .arg("--check-access")
                .status()
        })
        .is_ok_and(|s| s.success())
}

pub struct Keyboard {
    source: Ref,
    /// Modifiers currently held by us.
    flags: u64,
}

// SAFETY: a CGEventSource may be used from any one thread at a time, which
// `&mut self` on every method guarantees.
unsafe impl Send for Keyboard {}

/// evdev key code to macOS virtual key code (`HIToolbox/Events.h`, ANSI
/// positions). `None`: no such key on a Mac, or not possible with CGEvent.
fn mac_key(code: u16) -> Option<u16> {
    Some(match code {
        1 => 53,                                                                     // Escape
        2..=11 => [18, 19, 20, 21, 23, 22, 26, 28, 25, 29][usize::from(code - 2)],   // 1..9, 0
        12 => 27,                                                                    // -
        13 => 24,                                                                    // =
        14 => 51,                                                                    // Backspace
        15 => 48,                                                                    // Tab
        16..=25 => [12, 13, 14, 15, 17, 16, 32, 34, 31, 35][usize::from(code - 16)], // qwertyuiop
        26 => 33,                                                                    // [
        27 => 30,                                                                    // ]
        28 => 36,                                                                    // Return
        KEY_LEFTCTRL => 59,
        30..=38 => [0, 1, 2, 3, 5, 4, 38, 40, 37][usize::from(code - 30)], // asdfghjkl
        39 => 41,                                                          // ;
        40 => 39,                                                          // '
        41 => 50,                                                          // `
        KEY_LEFTSHIFT => 56,
        43 => 42,                                                    // backslash
        44..=50 => [6, 7, 8, 9, 11, 45, 46][usize::from(code - 44)], // zxcvbnm
        51 => 43,                                                    // ,
        52 => 47,                                                    // .
        53 => 44,                                                    // /
        KEY_LEFTALT => 58,
        57 => 49, // Space
        58 => 57, // Caps Lock
        59..=68 => [122, 120, 99, 118, 96, 97, 98, 100, 101, 109][usize::from(code - 59)], // F1..F10
        87 => 103,                                                                         // F11
        88 => 111,                                                                         // F12
        KEY_RIGHTALT => 61,
        102 => 115, // Home
        103 => 126, // Up
        104 => 116, // Page Up
        105 => 123, // Left
        106 => 124, // Right
        107 => 119, // End
        108 => 125, // Down
        109 => 121, // Page Down
        110 => 114, // Insert (Help)
        111 => 117, // Delete
        KEY_LEFTMETA => 55,
        183..=190 => [105, 107, 113, 106, 64, 79, 80, 90][usize::from(code - 183)], // F13..F20
        _ => return None,
    })
}

/// Volume, mute and media keys: macOS ignores them as keyboard events and
/// acts on them only as system-defined events (`NX_SUBTYPE_AUX_CONTROL_BUTTONS`)
/// carrying the key's `NX_KEYTYPE_*` (`IOKit/hidsystem/ev_keymap.h`).
fn aux_key(code: u16) -> Option<isize> {
    Some(match code {
        113 => 7,  // NX_KEYTYPE_MUTE
        114 => 1,  // NX_KEYTYPE_SOUND_DOWN
        115 => 0,  // NX_KEYTYPE_SOUND_UP
        163 => 17, // NX_KEYTYPE_NEXT
        164 => 16, // NX_KEYTYPE_PLAY
        165 => 18, // NX_KEYTYPE_PREVIOUS
        _ => return None,
    })
}

/// `data1` of an aux-button event: the key type, then the state (0xA down,
/// 0xB up).
fn aux_data1(key: isize, down: bool) -> isize {
    key << 16 | aux_state(down) << 8
}

fn aux_state(down: bool) -> isize {
    if down {
        0xA
    } else {
        0xB
    }
}

/// Flags a Mac keyboard sends with the key itself: arrows and the other
/// navigation and function keys carry Fn. Set for exactly those keys; a
/// letter with a stray Fn is a system shortcut (Fn+E opens the emoji panel),
/// so nothing is taken over from the system's current state.
fn own_flags(mac: u16) -> u64 {
    match mac {
        123..=126 => FLAG_FN | FLAG_KEYPAD,
        114..=117 | 119 | 121 => FLAG_FN, // Help, Home, Page Up, Delete, End, Page Down
        64 | 79 | 80 | 90 | 96..=101 | 103 | 105..=107 | 109 | 111 | 113 | 118 | 120 | 122 => {
            FLAG_FN
        } // F1..F20
        _ => 0,
    }
}

fn modifier_flag(code: u16) -> u64 {
    match code {
        KEY_LEFTSHIFT => FLAG_SHIFT,
        KEY_LEFTCTRL => FLAG_CONTROL,
        KEY_LEFTALT | KEY_RIGHTALT => FLAG_OPTION,
        KEY_LEFTMETA => FLAG_COMMAND,
        _ => 0,
    }
}

impl Keyboard {
    pub fn open(_codes: &[u16]) -> io::Result<Keyboard> {
        // Also means: this process started without the permission.
        static ASKED: AtomicBool = AtomicBool::new(false);
        let denied = || {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "no Accessibility permission",
            ))
        };
        if ASKED.load(Ordering::Relaxed) {
            if !allowed_if_restarted() {
                return denied();
            }
            // macOS 26 also refused the receiver's keyboard interface to a
            // process that was running before the permission was given.
            if !RESTART.swap(true, Ordering::Relaxed) {
                log!("Accessibility allowed; restarting to use it");
                let _ = signal_hook::low_level::raise(signal_hook::consts::SIGTERM);
            }
            return denied();
        }
        // SAFETY: plain C calls without arguments or with a constant.
        unsafe {
            if !allowed() {
                ASKED.store(true, Ordering::Relaxed);
                CGRequestPostEventAccess();
                return denied();
            }
            let source = CGEventSourceCreate(SOURCE_HID_STATE);
            if source.is_null() {
                return Err(io::Error::other("CGEventSourceCreate failed"));
            }
            Ok(Keyboard { source, flags: 0 })
        }
    }

    fn post(&mut self, code: u16, down: bool) -> io::Result<()> {
        if let Some(key) = aux_key(code) {
            return post_aux(key, down);
        }
        let Some(key) = mac_key(code) else {
            if down {
                log!("key code {code} has no macOS equivalent; skipped");
            }
            return Ok(());
        };
        let modifier = modifier_flag(code);
        if down {
            self.flags |= modifier;
        } else {
            self.flags &= !modifier;
        }
        // SAFETY: `source` is a live CGEventSource; the event is checked and
        // released once.
        unsafe {
            let ev = CGEventCreateKeyboardEvent(self.source, key, down);
            if ev.is_null() {
                return Err(io::Error::other("CGEventCreateKeyboardEvent failed"));
            }
            CGEventSetFlags(ev, own_flags(key) | self.flags);
            CGEventPost(TAP_HID, ev);
            CFRelease(ev);
        }
        Ok(())
    }

    pub fn down(&mut self, mods: &[u16], key: u16) -> io::Result<()> {
        for m in held_mods(mods, key) {
            self.post(*m, true)?;
        }
        self.post(key, true)?;
        sleep(Duration::from_millis(4));
        Ok(())
    }

    pub fn up(&mut self, mods: &[u16], key: u16) -> io::Result<()> {
        self.post(key, false)?;
        for m in held_mods(mods, key).iter().rev() {
            self.post(*m, false)?;
        }
        sleep(Duration::from_millis(4));
        Ok(())
    }

    pub fn tap(&mut self, mods: &[u16], key: u16) -> io::Result<()> {
        self.down(mods, key)?;
        self.up(mods, key)
    }

    /// Type one key quickly (for dictated text).
    pub fn type_key(&mut self, mods: &[u16], key: u16) -> io::Result<()> {
        for m in mods {
            self.post(*m, true)?;
        }
        self.post(key, true)?;
        sleep(Duration::from_millis(1));
        self.post(key, false)?;
        for m in mods.iter().rev() {
            self.post(*m, false)?;
        }
        sleep(Duration::from_millis(1));
        Ok(())
    }

    /// Scroll by lines; positive is up, as on Linux.
    pub fn wheel(&mut self, steps: i32) -> io::Result<()> {
        for _ in 0..steps.unsigned_abs() {
            // SAFETY: as in `post`.
            unsafe {
                let ev = CGEventCreateScrollWheelEvent2(
                    self.source,
                    SCROLL_UNIT_LINE,
                    1,
                    steps.signum(),
                    0,
                    0,
                );
                if ev.is_null() {
                    return Err(io::Error::other("CGEventCreateScrollWheelEvent2 failed"));
                }
                CGEventPost(TAP_HID, ev);
                CFRelease(ev);
            }
            sleep(Duration::from_millis(4));
        }
        Ok(())
    }
}

/// Modifiers to hold with `key`: none with a volume, mute or media key, which
/// macOS would take for another shortcut (Option+volume opens Sound settings).
fn held_mods(mods: &[u16], key: u16) -> &[u16] {
    if aux_key(key).is_some() {
        &[]
    } else {
        mods
    }
}

/// Press or release a volume, mute or media key as the Mac's keyboard does: an
/// `NSEventTypeSystemDefined` event of subtype `NX_SUBTYPE_AUX_CONTROL_BUTTONS`.
fn post_aux(key: isize, down: bool) -> io::Result<()> {
    let state = aux_state(down);
    autoreleasepool(|_| {
        let event = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::SystemDefined,
            NSPoint::new(0.0, 0.0),
            NSEventModifierFlags((state << 8) as usize),
            0.0,
            0,
            None,
            SUBTYPE_AUX_CONTROL_BUTTONS,
            aux_data1(key, down),
            -1,
        )
        .ok_or_else(|| io::Error::other("NSEvent otherEventWithType failed"))?;
        let cg = event
            .CGEvent()
            .ok_or_else(|| io::Error::other("NSEvent has no CGEvent"))?;
        // SAFETY: `cg` is a live CGEvent, retained until the end of this block.
        unsafe { CGEventPost(TAP_HID, Retained::as_ptr(&cg).cast()) };
        Ok(())
    })
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        // SAFETY: created in `open`, released only here.
        unsafe { CFRelease(self.source) };
    }
}

#[cfg(test)]
mod tests {
    use super::{aux_data1, aux_key, mac_key, own_flags, FLAG_FN, FLAG_KEYPAD};
    use agentally_config::keys::{char_key, key_code, parse_combo};

    #[test]
    fn everything_typeable_has_a_mac_key() {
        for c in (' '..='~').chain(['\n', '\t']) {
            let (code, _) = char_key(c).unwrap_or_else(|| panic!("{c:?} has no key"));
            assert!(mac_key(code).is_some(), "{c:?} (evdev {code})");
        }
    }

    #[test]
    fn volume_and_media_keys_are_aux_buttons() {
        for (name, nx) in [
            ("VolumeUp", 0),
            ("VolumeDown", 1),
            ("Mute", 7),
            ("PlayPause", 16),
            ("Next", 17),
            ("Previous", 18),
        ] {
            let code = key_code(name).unwrap();
            assert_eq!(aux_key(code), Some(nx), "{name}");
        }
        for c in (' '..='~').chain(['\n', '\t']) {
            assert_eq!(aux_key(char_key(c).unwrap().0), None, "{c:?}");
        }
        for name in ["Return", "Escape", "F1", "Up", "Stop", "MicMute", "ctrl"] {
            assert_eq!(aux_key(parse_combo(name).unwrap().key), None, "{name}");
        }
    }

    #[test]
    fn aux_button_data() {
        assert_eq!(aux_data1(0, true), 0x0A00);
        assert_eq!(aux_data1(0, false), 0x0B00);
        assert_eq!(aux_data1(7, true), 0x7_0A00);
        assert_eq!(aux_data1(1, false), 0x1_0B00);
        assert_eq!(aux_data1(16, true), 0x10_0A00);
    }

    #[test]
    fn only_navigation_and_function_keys_carry_fn() {
        for c in (' '..='~').chain(['\n', '\t']) {
            assert_eq!(
                own_flags(mac_key(char_key(c).unwrap().0).unwrap()),
                0,
                "{c:?}"
            );
        }
        for name in [
            "Escape",
            "Return",
            "Backspace",
            "ctrl",
            "shift",
            "alt",
            "super",
        ] {
            assert_eq!(
                own_flags(mac_key(parse_combo(name).unwrap().key).unwrap()),
                0,
                "{name}"
            );
        }
        let nav = ["Home", "End", "PageUp", "PageDown", "Delete"].map(str::to_owned);
        for name in nav.into_iter().chain((1..=20).map(|n| format!("F{n}"))) {
            assert_eq!(
                own_flags(mac_key(key_code(&name).unwrap()).unwrap()),
                FLAG_FN,
                "{name}"
            );
        }
        for name in ["Up", "Down", "Left", "Right"] {
            assert_eq!(
                own_flags(mac_key(key_code(name).unwrap()).unwrap()),
                FLAG_FN | FLAG_KEYPAD,
                "{name}"
            );
        }
    }

    #[test]
    fn known_positions() {
        for (name, mac) in [
            ("a", 0),
            ("e", 14),
            ("l", 37),
            ("m", 46),
            ("p", 35),
            ("z", 6),
            ("1", 18),
            ("5", 23),
            ("6", 22),
            ("0", 29),
            ("Return", 36),
            ("Escape", 53),
            ("space", 49),
            ("Up", 126),
            ("Down", 125),
            ("Left", 123),
            ("Right", 124),
            ("F1", 122),
            ("F10", 109),
            ("F11", 103),
            ("F12", 111),
            ("F13", 105),
            ("F20", 90),
            ("Delete", 117),
        ] {
            assert_eq!(mac_key(key_code(name).unwrap()), Some(mac), "{name}");
        }
        assert_eq!(mac_key(key_code("F21").unwrap()), None);
        assert_eq!(mac_key(key_code("print").unwrap()), None);
    }
}
