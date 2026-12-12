//! Minimal virtual keyboard + wheel over `/dev/uinput` (works on Wayland and
//! X11 alike, since the compositor sees it as a real device).

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::thread::sleep;
use std::time::Duration;

const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
const UI_SET_RELBIT: libc::c_ulong = 0x4004_5566;
const UI_DEV_SETUP: libc::c_ulong = 0x405c_5503;
const UI_DEV_CREATE: libc::c_ulong = 0x5501;
const UI_DEV_DESTROY: libc::c_ulong = 0x5502;

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const SYN_REPORT: u16 = 0;
const REL_X: u16 = 0;
const REL_Y: u16 = 1;
const REL_WHEEL: u16 = 8;
const BTN_LEFT: u16 = 0x110;
const BUS_VIRTUAL: u16 = 0x06;

#[repr(C)]
struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
struct UinputSetup {
    id: InputId,
    name: [u8; 80],
    ff_effects_max: u32,
}

#[repr(C)]
struct InputEvent {
    time: libc::timeval,
    kind: u16,
    code: u16,
    value: i32,
}

pub struct Keyboard {
    file: File,
}

fn ioctl(f: &File, req: libc::c_ulong, arg: libc::c_ulong) -> io::Result<()> {
    // SAFETY: plain uinput ioctls on an fd we own; `arg` is an int or a
    // pointer to a live, correctly laid out struct.
    let r = unsafe { libc::ioctl(f.as_raw_fd(), req as _, arg) };
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Shown when key actions cannot run.
pub const OPEN_HINT: &str = "cannot open /dev/uinput";
pub const PERMISSION_HINT: &str = "install packaging/linux/70-agentally.rules";

impl Keyboard {
    pub fn open(codes: &[u16]) -> io::Result<Keyboard> {
        let file = OpenOptions::new().write(true).open("/dev/uinput")?;
        ioctl(&file, UI_SET_EVBIT, EV_KEY.into())?;
        ioctl(&file, UI_SET_EVBIT, EV_REL.into())?;
        ioctl(&file, UI_SET_EVBIT, EV_SYN.into())?;
        for c in codes {
            ioctl(&file, UI_SET_KEYBIT, (*c).into())?;
        }
        // A pointer's axes and button make libinput accept the wheel.
        ioctl(&file, UI_SET_KEYBIT, BTN_LEFT.into())?;
        for r in [REL_X, REL_Y, REL_WHEEL] {
            ioctl(&file, UI_SET_RELBIT, r.into())?;
        }
        let mut setup = UinputSetup {
            id: InputId {
                bustype: BUS_VIRTUAL,
                vendor: 0xfff1,
                product: 0x00dd,
                version: 1,
            },
            name: [0; 80],
            ff_effects_max: 0,
        };
        let name = b"agentally virtual keyboard";
        setup.name[..name.len()].copy_from_slice(name);
        ioctl(
            &file,
            UI_DEV_SETUP,
            &setup as *const UinputSetup as libc::c_ulong,
        )?;
        ioctl(&file, UI_DEV_CREATE, 0)?;
        // Give udev and the compositor time to pick the device up.
        sleep(Duration::from_millis(300));
        Ok(Keyboard { file })
    }

    fn emit(&mut self, kind: u16, code: u16, value: i32) -> io::Result<()> {
        let ev = InputEvent {
            time: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            kind,
            code,
            value,
        };
        // SAFETY: InputEvent is repr(C) plain data, matching struct input_event.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                &ev as *const InputEvent as *const u8,
                std::mem::size_of::<InputEvent>(),
            )
        };
        self.file.write_all(bytes)
    }

    fn sync(&mut self) -> io::Result<()> {
        self.emit(EV_SYN, SYN_REPORT, 0)?;
        sleep(Duration::from_millis(4));
        Ok(())
    }

    pub fn down(&mut self, mods: &[u16], key: u16) -> io::Result<()> {
        for m in mods {
            self.emit(EV_KEY, *m, 1)?;
        }
        self.sync()?;
        self.emit(EV_KEY, key, 1)?;
        self.sync()
    }

    pub fn up(&mut self, mods: &[u16], key: u16) -> io::Result<()> {
        self.emit(EV_KEY, key, 0)?;
        self.sync()?;
        for m in mods.iter().rev() {
            self.emit(EV_KEY, *m, 0)?;
        }
        self.sync()
    }

    pub fn tap(&mut self, mods: &[u16], key: u16) -> io::Result<()> {
        self.down(mods, key)?;
        self.up(mods, key)
    }

    /// Type one key quickly (for dictated text): one report per transition,
    /// 1 ms apart, no separate report for absent modifiers.
    pub fn type_key(&mut self, mods: &[u16], key: u16) -> io::Result<()> {
        let pause = Duration::from_millis(1);
        for m in mods {
            self.emit(EV_KEY, *m, 1)?;
        }
        for (value, last) in [(1, false), (0, true)] {
            self.emit(EV_KEY, key, value)?;
            if last {
                for m in mods.iter().rev() {
                    self.emit(EV_KEY, *m, 0)?;
                }
            }
            self.emit(EV_SYN, SYN_REPORT, 0)?;
            sleep(pause);
        }
        Ok(())
    }

    pub fn wheel(&mut self, steps: i32) -> io::Result<()> {
        let one = steps.signum();
        for _ in 0..steps.unsigned_abs() {
            self.emit(EV_REL, REL_WHEEL, one)?;
            self.sync()?;
        }
        Ok(())
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        // Destroying the device releases anything still held.
        let _ = ioctl(&self.file, UI_DEV_DESTROY, 0);
    }
}
