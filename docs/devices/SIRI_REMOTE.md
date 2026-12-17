# Siri Remote (2nd generation, A2540)

Findings from step 1 of the multi-device design
(`docs/superpowers/specs/2026-12-16-multi-device-design.md`), recorded on
2026-12-16 with the remote paired to `ser9max` (Ubuntu, kernel 7.0,
BlueZ 5.85). The capture is in `fixtures/siri_remote/linux-gatt.txt`.

## Summary

- On Linux the remote never shows up as a keyboard. BlueZ's `hog` plugin
  creates a HID device (`0005:004C:0314`, `hid-generic`), but its report map is
  a vendor-page facade. The kernel makes a `hidraw` node and no evdev node, so
  **the evdev/grab approach in the design does not apply on Linux**.
- After one enable write, every button and ring direction arrives as its own
  bit. The ring directions are separate buttons, not a click plus a position.
  Touch and microphone audio arrive too, as BlueZ GATT notifications that any
  desktop user can subscribe to over D-Bus.
- Because the remote produces no desktop input at all, there is no wake-press
  leak on Linux.
- Neither third-party library fits. The1TrueJoe/siri-remote (MIT) hard-codes
  first-generation handles (A1513/A1962). azais-corentin/siri-remote (GPL-3.0)
  targets the 3rd generation (A2854). The protocol facts below were checked on
  this remote; no third-party code is needed.

## Pairing on Linux

- Pairing mode: hold **Back (‹) + Volume Up** for about 5 s. Keep the remote
  within half a metre, and keep an Apple TV it knows unplugged.
- While in pairing mode it advertises with no name, from a random address that
  changes every ~20 s, with the HID service (0x1812), appearance 0x03c0 and
  Apple manufacturer data `07 0d 02 14 03 02 <identity address, 6 bytes>
  4a 4c 4b`. Desktop Bluetooth settings hide nameless devices, so it never
  appears there.
- Pairing through GNOME's agent fails with
  `org.bluez.Error.AuthenticationFailed`. It succeeds with a **NoInputNoOutput**
  (Just Works) agent: `bluetoothctl` → `agent NoInputNoOutput`,
  `default-agent`, `scan le`, `pair <addr>`, `trust <addr>`, `connect <addr>`.
- Once bonded, it uses its public identity address, and its Bluetooth name is
  its serial number (12 characters). Modalias `bluetooth:v004Cp0314d0001`.
  Battery is reported through the standard Battery Service and shows in
  BlueZ (`Battery Percentage`).

## GATT layout (HID service 0x1812)

Report Reference descriptors read on this remote:

| Characteristic | Report ID | Type | Content |
|---|---|---|---|
| char0035 | 0xFA | input | microphone audio (Opus) |
| char0039 | 0xFB | input | buttons |
| char003d | 0xFC | input | touch |
| char0041 | 0x60 | input | unknown |
| char0045 | 0xFD | input | unknown |
| char0049 | 0xFE | input | unknown |
| char004d | 0xF0 | feature | **enable**: write `AF` |
| char0050 | 0xF1 | feature | unknown |

Other services: Device Information, Battery, Bond Management, and vendor
services `8341f2b4-…` and `f5873412-…`.

The report map the kernel gets declares only vendor-page Feature 0xB8 and Input
0x04, neither of which exists in GATT. hid-core therefore drops the real input
reports before `hidraw` sees them.

## Enable

The remote sends nothing until the host writes `AF` to feature report 0xF0.
This works through the kernel node with `hog` left running:
`ioctl(fd, HIDIOCSFEATURE(2), [0xF0, 0xAF])` on the remote's `hidraw` node
(BlueZ looks the report up by Report Reference and writes the byte over GATT).
It needs write access to that `hidraw` node, which is root-only by default.
A udev `uaccess` rule for `004C:0314` on the `hidraw` subsystem would make it a
desktop-user action. The enable has to be repeated after every reconnect.

## Buttons (report 0xFB, 2 bytes, bit set while held)

| Byte | 0x01 | 0x02 | 0x04 | 0x08 | 0x10 | 0x20 | 0x40 | 0x80 |
|---|---|---|---|---|---|---|---|---|
| 0 | TV | Volume Up | Volume Down | Select | Power | Siri | Back | Mute |
| 1 | Play/Pause | Up | Right | Down | Left | | | |

All twelve buttons pressed in the capture decoded correctly, in order. Power
was not pressed, and its bit comes from the third-party notes. A release is a
report with no bits set.

## Touch (report 0xFC)

11-byte reports at about 66 Hz while a finger is on the surface, including
during ring presses. The layout (sequence, status, packed 12-bit X/Y per
finger) is out of scope until swipes are designed.

## Microphone (report 0xFA)

While Siri is held, 99-byte reports at about 50 per second (one Opus frame
each, about 20 ms of audio). The capture has 36 packets for a 0.7 s hold. They
arrived **whole over plain BlueZ notifications** at the default connection
interval, unlike the 23-byte truncation reported for other setups. Decoding
(Opus) and checking the audio quality are still to do.

## macOS

Not recorded yet: the remote is paired with the Linux machine. Third-party
notes say macOS's own HID stack sends the enable itself and presents the
remote as Consumer-page HID usages (ring 0x42–0x45, select 0x80, play/pause
0xCD, volume 0xE9/0xEA, mute 0xE2, power 0x30, Siri 0x04, TV 0x223/0x60, back
0x224), readable with IOHIDManager. To confirm on the Mac.

## Recommendation for step 4

- Linux driver: BlueZ D-Bus. Find the bonded remote by modalias, subscribe
  (`StartNotify`) to report characteristics 0xFB (and later 0xFA/0xFC), and send
  the enable through `hidraw` after every connect. Ship a udev rule for the
  `hidraw` node. No BlueZ config change and no root at run time.
- Pairing needs its own setup step (a Just Works agent), because the desktop
  cannot pair it.
- macOS driver: IOHID Consumer usages, after confirming them on the Mac.
- The microphone is within reach on Linux. It is still a later feature.
