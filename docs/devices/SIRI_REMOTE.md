# Apple TV Siri Remote (2nd generation, A2540)

Findings from step 1 of the multi-device design
(`docs/superpowers/specs/2026-12-16-multi-device-design.md`), recorded on
2026-12-16 with the remote paired to `ser9max` (Ubuntu, kernel 7.0,
BlueZ 5.85). The capture is in `fixtures/siri_remote/linux-gatt.txt`.

> **Status:** agentally supports the Apple TV Siri Remote as of the next release
> (see the changelog). This page keeps the measurements the drivers rest on.

## How agentally drives it

On Linux, `siri_remote_linux.rs` subscribes to the report 0xFB notifications
over BlueZ's D-Bus API after writing the enable bytes (`F0 AF`) through
hidraw, and reads the battery from BlueZ. The udev rule in
`packaging/linux/70-agentally.rules` gives the user access to the hidraw node.

On macOS, `siri_remote_macos.rs` reads the remote through hidapi (this needs
the Input Monitoring permission). While the remote is the active device it
sets a per-device `hidutil` key mapping so macOS ignores its buttons, and it
clears the mapping when the device is released. There is no battery on macOS.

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
  appears there. Only this advertisement (`07 0d 02 14 03 …`) is pairable: the
  same type with another third byte is a remote that still remembers another
  host, and it refuses to pair.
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

Recorded on 2026-12-16 on a Mac mini (M1, macOS 27.2.1). The capture is in
`fixtures/siri_remote/macos-iohid.txt`. Tools: `packaging/macos/agentally-siri-pair.swift`
(pairing) and `tools/siriremote_mac.swift` (listing and capture).

### Pairing on macOS

- System Settings → Bluetooth lists the remote in pairing mode as
  "Bluetooth Device", under a new entry each time its address changes, and
  Connect failed every time. A remote still bonded to another host also
  takes itself back to that host.
- CoreBluetooth pairs it: scan for the pairing-mode advertisement (Apple
  manufacturer data `4c 00 07 0d 02 14 03 …`; bytes 5–6 are the product,
  0x0314), connect within a second, and subscribe to the Battery Level
  characteristic. macOS bonds with Just Works, without a dialog. This needs
  the Bluetooth permission (Terminal, or the app with
  `NSBluetoothAlwaysUsageDescription`).
- Once bonded it is listed under its serial number, vendor 0x004C, product
  0x0314, services HID and BLE.
- Over a Lightning cable it shows up as USB HID "Apple TV Remote" (vendor
  0x05AC, product 0x0314). The interface declares the same 0xFB button
  report, but no presses arrive, so the cable is for charging only.

### Input

- macOS sends the enable itself. IOHIDManager matching vendor 0x004C and
  product 0x0314 finds seven HID devices (buttons, Siri audio, touch as a
  digitizer, and vendor ones). Reading them needs the **Input Monitoring**
  permission. Without it the devices open but deliver nothing.
- The buttons device delivers the raw report **0xFB with the same 2-byte
  bitmap as on Linux** (table above), plus element values:

| Button | Usage | Button | Usage |
|---|---|---|---|
| Select | Consumer 0x80 | Play/Pause | Consumer 0xCD |
| Up / Down | Consumer 0x42 / 0x43 | Siri | Consumer 0x04 |
| Left / Right | Consumer 0x44 / 0x45 | Volume Up / Down | Consumer 0xE9 / 0xEA |
| Back | Generic Desktop 0x86 | Mute | Consumer 0xE2 |
| TV | Consumer 0x60 | Power | Consumer 0x30 |

  Power was not pressed. Its usage comes from the report descriptor.
  The USB interface's descriptor names TV 0x40 and Select 0x41 instead,
  for the same bits.

### Keeping the buttons from macOS

- Without anything in the way, macOS acts on the buttons (volume changed
  the output device).
- **Seize does not help.** Every device opened with
  `kIOHIDOptionsTypeSeizeDevice` successfully, and volume still changed.
  macOS handles the buttons through its own service
  (`AppleEmbeddedBluetoothButtons`), which seize does not hold.
- **A per-device key mapping does.** Setting `UserKeyMapping` on the
  remote's services, mapping every button usage to an unused one
  (`0xFF00000001`), stopped all reactions (volume, Siri, TV, play/pause)
  while every press still reached IOHIDManager:

  ```sh
  hidutil property --matching '{"VendorID":76,"ProductID":788}' \
    --set '{"UserKeyMapping":[{"HIDKeyboardModifierMappingSrc":0xC000000E9,"HIDKeyboardModifierMappingDst":0xFF00000001}, …]}'
  ```

  The keys are page << 32 | usage (Back is `0x100000086`). No root is
  needed. `hidutil property --get UserKeyMapping` reads it back as null
  even while it works. The mapping belongs to the service, so a reconnect
  that re-creates the services needs it set again (not yet observed: the
  remote stayed connected during the test).

### Battery

Not in the HID devices' properties or in `system_profiler`. The Battery
Service (0x180F) is readable through CoreBluetooth (it read 95%).

## Recommendation for step 4

- Linux driver: BlueZ D-Bus. Find the bonded remote by modalias, subscribe
  (`StartNotify`) to report characteristics 0xFB (and later 0xFA/0xFC), and send
  the enable through `hidraw` after every connect. Ship a udev rule for the
  `hidraw` node. No BlueZ config change and no root at run time.
- Pairing needs its own setup step on both systems (a Just Works agent on
  Linux, CoreBluetooth on macOS), because neither desktop pairs it.
- macOS driver: IOHIDManager on vendor 0x004C, product 0x0314, decoding
  the raw 0xFB report with the Linux decoder; a per-device `UserKeyMapping`
  while active instead of seize; pairing and battery through CoreBluetooth.
- The microphone is within reach on Linux. It is still a later feature.
