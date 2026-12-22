# PicoKey support (keys and knob, no lights)

Short design, approved by the user on 2026-12-22. It follows the multi-device
design (`2026-12-16-multi-device-design.md`), whose "Later" section left the
PicoKey until one was in hand.

## Intent

Agentally should drive the SikaiCase PicoKey the way it drives the AU05. Its
three keys and its knob become agentally controls. It has no lights agentally
can drive, so agent state shows only on the menu bar or tray icon. The user
wants the PicoKey on Linux and on macOS.

## What was measured (ser9max, USB, 2026-12-22)

- USB `514c:8850` "Jieli Technology USB Composite Device". Interfaces 0–1 are
  a USB microphone. Interface 2 is a vendor HID channel (usage page 0xFF00,
  report 3, 63 bytes each way); it sent nothing during key presses.
  Interface 3 is the keyboard, consumer and mouse HID.
- Its factory key settings send these reports on interface 3:
  - Push-to-talk: keyboard report 1 with modifiers `0x09` (LeftCtrl and
    LeftGUI) and no keycode.
  - Yes: Enter (`0x28`).
  - No: Backspace (`0x2A`).
  - Knob clockwise: consumer report 3, Volume Up (`0xE9`). Knob
    anti-clockwise: Volume Down (`0xEA`). Each click is a press and a release
    about 1 ms apart.
- The device sends only a press and a release for each key. Repeats come from
  the kernel, so holds can be measured.
- The knob only turns; it has no press.
- The only light is the charging light (red while charging, green when full).
  The keyboard interface's five standard LED outputs change nothing.
  No battery level is reported.

## Goals

- A device `picokey`, named "SikaiCase PicoKey", with controls `talk`, `yes`,
  `no` and `knob` (turns). `lights = false`, `battery = false`,
  `settings = false`.
- Default layout under `[devices.picokey]`:
  - `talk`: tap none, double `voice_toggle`, hold `voice`.
  - `yes`: tap and hold `voice_submit`.
  - `no`: tap `Escape`, double `orca_next`.
  - `knob`: left `Up`, right `Down`.
  - `voice_cancel = "no"`.
- Linux: agentally reads interface 3 through hidraw, and holds its evdev nodes
  exclusively (`grab.rs`) while the PicoKey is the active device, so the keys
  never reach the desktop. A udev rule (uaccess) covers its hidraw and event
  nodes.
- macOS: agentally reads interface 3 through hidapi (Input Monitoring),
  opened shared: macOS lets only root seize a keyboard (a seize fails with
  `kIOReturnNotPrivileged`, found on the Mac).
  While the PicoKey is active, a `hidutil` UserKeyMapping on `514c:8850` maps
  its six usages (LeftCtrl, LeftGUI, Enter, Backspace, Volume Up and Volume
  Down) to nothing. Release clears the mapping, as the Siri Remote's driver
  does.
- Setup and remove work as they do for any USB device. There is no pairing,
  and remove has nothing to unpair.
- Docs: `docs/devices/PICOKEY.md`, the config guide, CONFIG.md, the README
  and the CHANGELOG. A fixture with the captured reports, replayed in tests.

## Non-goals

- Lights, battery, the microphone as a voice source, the 2.4 GHz receiver,
  and the vendor channel.
- Key settings changed in the vendor app. Only the factory settings are
  recognised; this is documented.

## Anti-goals

- Taking over some other Jieli device that has the same generic USB ID.
  The PicoKey is used only after `agentally device setup picokey` (the
  existing "set up" gate), never on its own.
- Sending anything on the vendor channel, where firmware updates may travel.

## Approaches

1. **One pure report decoder (`picokey.rs`) and hidapi on both systems
   (chosen).** It works on the raw reports, with a thin driver on each
   system. On Linux it adds the grab used for the AU05; on macOS, the
   hidutil mapping used for the Siri Remote. One decoder can be tested
   against the real capture on any system.
2. **evdev on Linux and hidapi on macOS.** Two decoders that differ, and the
   evdev one can't be tested on macOS CI.
3. **A generic "standard keyboard" driver driven by a table in the config.**
   More general, but nothing else needs it yet, and it would invent
   config surface.

## Left to the builder

- Module layout. Share the hidutil and Input Monitoring helpers with
  the Siri Remote's driver rather than copying them.
- How interface 3 is found on each system (interface number or usage page).
- The setup prompt ("Press the push-to-talk key on the PicoKey").
