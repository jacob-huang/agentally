# SikaiCase PicoKey

Measured on 2026-12-22 with the PicoKey plugged into `ser9max` (Ubuntu,
kernel 7.0) by its USB cable (the knob's press on 2026-12-29), and on
2026-12-29 with the wireless PicoKey's 2.4 GHz receiver plugged into the
same machine through a KVM's USB hub. The
captures are in `fixtures/picokey/linux-hidraw.txt` (cable) and
`fixtures/picokey/linux-hidraw-wireless.txt` (receiver). The design is in
`docs/superpowers/specs/2026-12-22-picokey-design.md`.

> **Status:** agentally supports the PicoKey on Linux and macOS, by its USB
> cable or through the wireless PicoKey's 2.4 GHz receiver: its three keys
> and its knob (press and turn), no lights (see the changelog). This page
> keeps the measurements the driver rests on.

## How agentally drives it

`picokey_driver.rs` reads the keyboard interface (3 by cable, 2 on the
receiver) through hidapi, and `picokey.rs` decodes the reports, which are
the same on both. Nothing is ever sent to the PicoKey.

- **Linux:** while the PicoKey is the active device, agentally holds the
  interface's input devices (`grab.rs`, as for the AU05), so its keys don't
  reach the desktop. The kernel lets go when agentallyd exits. The udev rule
  in `packaging/linux/70-agentally.rules` gives the logged-in user the
  hidraw and event nodes of the keyboard interface only, not the cable's
  vendor interface.
- **macOS:** macOS lets only root seize (exclusively open) a keyboard, so
  agentally opens the interface shared. While the PicoKey is the active
  device, a `hidutil` key mapping maps the seven usages its keys send
  (LeftCtrl, LeftGUI, Enter, Backspace, RightAlt, Volume Up and Down) to
  nothing, as
  for the Siri Remote. The mapping names the PicoKey's USB location, so
  another device with the same generic ids keeps its keys. Handing the
  PicoKey back clears the mapping, unplugging drops it, and agentallyd
  clears one left by a crash when it starts. Reading it needs the Input
  Monitoring permission.

`514c:8850` and `4c4a:4155` are Jieli's generic composite ids, which other
gadgets share.
agentally therefore drives a PicoKey only after `agentally device setup
picokey`, never on its own.

## USB

By cable: `514c:8850`, "Jieli Technology" / "USB Composite Device", USB 1.1
full speed, bus powered.

| Interface | What |
| --- | --- |
| 0–1 | USB audio: a microphone (mono, 16-bit, 48 kHz) |
| 2 | Vendor HID: usage page `0xFF00`, report `3`, 63 bytes in and out. Silent during key presses. |
| 3 | Keyboard (report 1), mouse (report 2) and consumer control (report 3) |

The wireless PicoKey also has a wired mode. By its USB cable it is the
wired PicoKey above: `514c:8850`, the same interfaces and key descriptor,
and the same reports (`fixtures/picokey/linux-hidraw-wireless-cabled.txt`).
While it is on the cable its receiver, still plugged in, sends nothing, so
nothing of it reaches the desktop through the receiver.

The wireless PicoKey's 2.4 GHz receiver: `4c4a:4155`, "Jieli Technology" /
"USB Composite Device", USB 1.1 full speed, 100 mA. It has no vendor
interface.

| Interface | What |
| --- | --- |
| 0–1 | USB audio: a microphone (mono, 16-bit, 48 kHz) |
| 2 | Keyboard (report 1), mouse (reports 2 and 5) and consumer control (report 3), 16-byte reports |

## Keys (factory settings, keyboard interface)

The same reports by cable and through the receiver.

| Control | Report | Linux key |
| --- | --- | --- |
| Push-to-talk | `01 09 00 …`: modifiers LeftCtrl + LeftGUI, no keycode | `KEY_LEFTCTRL` + `KEY_LEFTMETA` |
| Yes | `01 00 00 28 …`: Enter | `KEY_ENTER` |
| No | `01 00 00 2a …`: Backspace | `KEY_BACKSPACE` |
| Knob press | `01 40 00 …`: modifier RightAlt, no keycode | `KEY_RIGHTALT` |
| Knob clockwise | `03 e9 00` then `03 00 00`: Volume Up | `KEY_VOLUMEUP` |
| Knob anti-clockwise | `03 ea 00` then `03 00 00`: Volume Down | `KEY_VOLUMEDOWN` |

- A key sends one report on press and one on release; repeats while held
  come from the kernel. So agentally can time holds. The knob press is a
  key like the others: RightAlt stays down while it is held, and turning
  the knob while pressed sends the volume steps in between, so it presses,
  holds and turns while pressed like the AU05's knob.
- Each knob click is a press and a release about 1 ms apart by cable (2 ms
  on the wireless PicoKey's cable), and about 12 ms apart through the
  receiver.
- With both a cable and the receiver plugged in, agentally reads the cable
  and holds only its keys; it moves to the receiver when the cable goes, and
  stays there until the receiver goes in turn.
- Keys changed in the PicoKey's own app (macOS and Windows) send other
  codes, which agentally doesn't recognise.

## Lights and battery

The only light is the charging light: red while charging, green when full.
No report mentions it, and the keyboard interface's five standard LED
outputs (Num Lock and the rest) change nothing on the PicoKey. No battery
level is reported over USB.

## Not done

- Over the receiver: whether the PicoKey sends anything when it wakes or
  goes out of range. The receiver stays plugged in either way, so
  agentally counts it as connected.
- The vendor channel (interface 2): only the vendor app could show what it
  carries. On Jieli chips it may carry firmware updates, so agentally sends
  nothing there.
- The microphone as a voice source.
