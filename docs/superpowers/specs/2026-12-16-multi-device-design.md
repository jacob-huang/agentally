# More than one kind of device: design

Status: for the user's approval, 2026-12-16.

## Intent

agentally drives exactly one device today, the Ulanzi AU05 keypad. Other
"vibe coding" controllers are appearing, and the goal is for agentally to be
the one tool for them, not an AU05 utility. Next on the list: the Apple TV
Siri Remote (A2540), the Xiaomi Bluetooth Remote 2 Pro (RC003-MS) and the
SikaiCase PicoKey, and others after that. What doesn't depend on a device
(agent sessions, voice, actions, the menus, the config) should be shared,
so that adding a device means adding one driver.

The user has the Siri Remote now. The Xiaomi remote and the PicoKey arrive
in late December 2026 or early January 2027. Every device must work on
both Linux and macOS.

## Decisions made in conversation

- **One device at a time.** agentally drives a single active device. There's
  no simultaneous use.
- **Switching is cheap after the first time.** The first time someone uses a
  device, they set it up. After that, switching to it needs no reinstall, no
  `agentally setup` run, no re-configuration and no root.
- **Each device keeps its own layout.** Bindings, and light patterns where a
  device has lights, are stored per device. Switching back restores exactly
  what the user had. Settings that aren't about a device (voice, speech-to-text,
  Orca, macros, sessions, hooks, coding-agent models, updates) stay shared.
- **Siri Remote: buttons and the click ring first.** Touchpad swipes come in
  a later version.
- **Approach A: device drivers inside agentallyd** (see Approaches).

## Goals

1. A device boundary in agentallyd. The main loop (gestures, bindings, voice,
   sessions, actions, config reload, status) talks to one active driver and
   never to the AU05 directly.
2. AU05 support moves behind that boundary with no visible change. Existing
   configs load and mean the same thing.
3. Device selection: automatic by default, switchable from the CLI and from
   all three menus (GNOME extension, Linux tray, macOS menu bar).
4. Per-device layouts in the config.
5. Menus and status that follow the device's capabilities: its name, its
   battery if it reports one, and lights only if it has them.
6. Siri Remote (A2540) support on Linux and macOS: buttons and click ring.
7. Groundwork the Xiaomi remote and the PicoKey can use when they arrive
   (see Later).

## Non-goals (this version)

- Several devices at once.
- Siri Remote touchpad swipes and scrolling.
- A device's own microphone (Xiaomi ATVV audio, the Siri Remote's private
  audio, the PicoKey's mic). Dictation keeps recording from the computer's
  microphone through `pw-record` or AudioQueue.
- Windows.
- Drivers as separate programs or plugins loaded at run time.
- Configuring a device's own firmware settings for devices other than the
  AU05 (`agentally device set …` stays AU05-only).

## Anti-goals (would count as failure even if it works)

- Any regression for AU05 users: a config that loaded before and no longer
  does, a binding that changes meaning, lights that behave differently, or
  setup asking them anything new.
- Switching devices that needs root, a reinstall or re-running setup.
- One device's layout leaking into another's, or a binding that silently
  applies to the wrong device.
- A new daemon breaking an older menu, tray or GNOME extension still running
  (they are updated separately; the GNOME extension only reloads at login).
- agentally grabbing a device it isn't driving. A non-active remote must keep
  working as an ordinary remote or keyboard.

## Constraints

- `agentally-api` changes are additive within `API_VERSION`. New fields get
  `#[serde(default)]`, and clients skip unknown events. The `Button` enum
  (key1, key2, key3, knob) appears in `Event::Button`, `Event::Gesture` and
  in clients, so new control names can't simply be added to it without old
  clients failing to parse those events.
- Config: `default.toml` is the commented reference, overlaid line by line
  with the user's file. Unknown fields are errors, and so they must stay.
- The CLAUDE.md doc rules: `config_guide.md` recipes are parsed in tests, and
  `AGENT_PROMPT` appears verbatim in README.md, docs/CONFIG.md and
  packaging/setup.sh. Every user-visible change gets a CHANGELOG line.
- Linux device access goes through udev `uaccess` rules shipped in the
  package (`packaging/linux/70-agentally.rules`). For switching to need no
  root, the rules for every supported device ship together and are
  installed on first setup.
- macOS: hidapi opens with seize by default (`grab_macos.rs`). Bluetooth HID
  devices will probably need the Input Monitoring permission, which setup
  asks for once.
- Every new driver gets tests without hardware. The AU05 replays decrypted
  captures from `fixtures/`, and new devices get recorded input in the same
  spirit.

## Approaches considered

- **A. Drivers inside agentallyd (chosen).** One Rust daemon with a driver
  interface. The AU05 code moves into an `au05` driver. A generic driver for
  devices that present as ordinary keyboards takes over both remotes using a
  key table per device, so the Xiaomi remote costs a table, not code. Chosen
  because it fits the single daemon already shipped on both systems and
  moves the AU05 code without rewriting it.
- **B. One external program per device, speaking to agentallyd over the
  socket.** This would let us reuse the Swift code in HyperVibe and
  viberemote, but that code runs only on macOS, so Linux still needs Rust.
  It also means more processes to install, start and keep at matching
  versions. Rejected.
- **C. Devices described entirely in config.** This works for plain-key
  remotes but can't drive the AU05's or PicoKey's lights, so it isn't enough
  on its own. Its useful part, the generic driver with a key table per
  device, is part of A.

## Design

### Devices and controls

- Each supported device has a stable id and a display name: `au05`
  ("Ulanzi AU05"), `siri_remote` ("Siri Remote"), and later `xiaomi_remote`
  and `picokey`.
- Each device declares its controls by name. A control is a button, or a
  button that also turns (the AU05 knob). Rotation gestures (`left`,
  `right`, `press_left`, `press_right`) are valid only on turning controls.
  - AU05: `key1`, `key2`, `key3`, `knob`, unchanged.
  - Siri Remote (A2540), to be confirmed by capture: `select` (ring centre),
    `up`, `down`, `left`, `right` (ring), `back`, `tv`, `play_pause`,
    `siri`, `volume_up`, `volume_down`, `mute`, `power`.
- Each device declares its capabilities: lights (and how many), a knob,
  battery reporting, on-device settings. The menus and validation use these.
- In the daemon, `Button` is replaced by a control id the driver defines.
  The gesture recognizer, bindings and voice logic work on control ids.

### Driver boundary

One driver is active at a time. It runs on the device thread and offers:

- find or open the device, and say whether it is present;
- events: control pressed or released, control turned (±n);
- status: connected, battery, and device-specific fields (receiver and
  firmware versions, key-unit online and mode for the AU05);
- show agent state (`AgentState` → its lights), and a no-op for devices
  without lights;
- release: give the device back as found. For the AU05 that means restore
  the original lights and hand back to the firmware, as on exit today. For
  input devices it means drop the grab.

The `engine.rs` policy (heartbeat, idle handoff, light diffs, restore) and
`native.rs`, `grab.rs`, `devsettings.rs`, `repair.rs` stay as they are,
owned by the `au05` driver. `Controls` in `device.rs` (gestures, voice,
actions, reload) becomes the device-neutral loop.

### Siri Remote on Linux (amended after step 1)

Step 1 found that the Siri Remote never shows up as a keyboard on Linux
(`docs/devices/SIRI_REMOTE.md`), so the generic input driver below does not
apply to it there. Its Linux driver instead:

- finds the bonded remote through BlueZ over D-Bus (modalias
  `bluetooth:v004Cp0314`); present means connected;
- after every connect, writes the enable (`F0 AF`) through the remote's
  `hidraw` node, made writable for the desktop user by a shipped udev rule,
  and subscribes to the button report (0xFB, found by its Report Reference)
  as a GATT notification;
- needs no grab: the remote's buttons never reach the desktop on Linux, so
  there is no wake-press leak, and a remote that is not active is simply
  not listened to;
- takes the battery from BlueZ.

The desktop's Bluetooth settings cannot pair it (it advertises with no name,
and pairing works only with a Just Works agent), so setting it up on Linux
includes pairing it (below).

### Siri Remote on macOS (amended after the Mac capture)

The Mac capture (`docs/devices/SIRI_REMOTE.md`, macOS section) confirmed
IOHID input but changed how the driver keeps the buttons from the system:

- macOS sends the enable itself and presents the remote as HID devices
  (vendor 0x004C, product 0x0314, transport Bluetooth Low Energy). An
  IOHIDManager matching that pair delivers the same raw 0xFB report as on
  Linux, so both drivers share one decoder. Reading needs the Input
  Monitoring permission.
- **Seize does not keep the buttons from the system.** The open succeeds,
  but macOS acts on the buttons through its own service
  (`AppleEmbeddedBluetoothButtons`), which sits outside the device seize
  holds. Instead, while the remote is the active device, the driver sets a
  per-device `UserKeyMapping` on the remote's HID services (what
  `hidutil property --matching '{"VendorID":76,"ProductID":788}' --set …`
  does) that maps all thirteen buttons to an unused usage, and clears it on
  release. The raw reports still reach the driver; macOS does nothing with
  the buttons. It needs neither root nor seize. The mapping belongs to the
  service, so the driver sets it again whenever the remote's services
  appear (an IOHID matching callback). A press that arrives before that is
  the wake-press leak this design already accepts.
- System Settings cannot pair it reliably (it lists the nameless remote as
  "Bluetooth Device" under changing addresses). Pairing works through
  CoreBluetooth: wait for the pairing-mode advertisement (Apple
  manufacturer data `07 0d .. 14 03`), connect at once, and subscribe to
  the battery level, which makes macOS bond (Just Works). That needs the
  Bluetooth permission (`NSBluetoothAlwaysUsageDescription` in the app's
  Info.plist).
- Battery: macOS does not report this remote's battery in IOKit or
  `system_profiler`. The driver reads it from the Battery Service through
  CoreBluetooth (same permission), or shows no battery.
- Over a Lightning cable the remote shows up as USB HID (vendor 0x05AC) but
  sends no button reports, so the cable is for charging only.

### Generic input driver (both remotes)

- These devices pair over Bluetooth with the computer and show up as
  ordinary keyboards or consumer-control devices.
- Linux: find the device's evdev nodes (by name, or by Bluetooth
  vendor:product), grab them with EVIOCGRAB while active, and read key
  events.
- macOS: open the device through hidapi or IOHID with seize, and read its
  input reports.
- A per-device table (in code, one per device) maps key codes or HID usages
  to control names, and gives the matching rules for the device.
- The Siri Remote's ring directions are in scope whatever way they arrive.
  The user asked for "buttons and ring first". If step 1 shows the ring
  arriving as a click plus a touch position rather than as separate keys, the
  Siri Remote driver decodes the position into `up`/`down`/`left`/`right`.
  That is still not swipe support. The Xiaomi remote's plain-table plan is
  unaffected.
- Battery comes from the OS where it is reported: `power_supply` on Linux,
  IOKit on macOS. If the OS doesn't report it, there is no battery.
- When the device isn't active, or agentallyd isn't running, it is not
  grabbed and behaves as an ordinary remote.
- **Wake-press leak, accepted for now (decided by the user).** When a
  Bluetooth remote reconnects, its input nodes are recreated, and the first
  press can reach the desktop before agentallyd grabs them. This version
  accepts that. The driver grabs new nodes as soon as they appear (udev
  monitor on Linux, an IOHID matching callback on macOS) rather than by
  polling. Step 1 measures how often the leak happens, for a later decision.
  Hiding the remote from the desktop permanently is not an option, because
  of the anti-goal about non-active devices.

### Choosing the active device

- **Sticky (decided by the user).** The active device stays active while it
  is absent, for example a Bluetooth remote asleep, and the daemon waits for
  it. agentally changes device on its own only at start, and only when the
  last active device is missing then. In that case it takes a set-up device
  that is present, preferring the one active most recently. Otherwise the
  device changes only when the user picks one (menu or CLI).
- Devices that aren't active are not watched. Pressing one does not switch
  to it.
- **Automatic vs chosen.** "Automatic" (the default) allows the start-time
  fallback above. A device the user picked explicitly is waited for even at
  start. Choosing "Automatic" in the menu or `device use auto` goes back to
  the default.
- The choice is runtime state, kept in agentally's state directory, not in
  config.toml. Switching never rewrites the user's config.
- On a switch, the old driver releases its device before the new one opens
  its own.
- A device counts as **set up** once setup has run for it: rules or
  permissions in place and one press seen. Devices that aren't set up are
  listed but not chosen automatically.

### Config shape

- Device-specific tables go under `[devices.<id>]`:
  - `[devices.<id>.bindings.<control>]`: gestures → actions, as today;
  - `[devices.<id>.lights.<state>]`: only for devices with lights;
  - `[profiles.<name>.devices.<id>.bindings.<control>]` for per-app profiles.
- **AU05 compatibility.** The existing top-level `[bindings.*]`,
  `[lights.*]`, `[device]`, `voice.cancel` and
  `[profiles.<name>.bindings.*]` keep meaning the AU05, forever. Setting the
  same AU05 table both ways is an error that names both places.
- `default.toml` ships a default layout for every supported device, so a new
  device works on first use with nothing in the user's file.
- Validation checks control names and gestures against the named device's
  controls and capabilities. For example, `[devices.siri_remote.lights.*]`
  is an error because the device has no lights.
- `voice.cancel` names an AU05 control today. Each device gets its own
  equivalent, `devices.<id>.voice_cancel`.
- `voice.source = "auto"` follows the active device (my call): the AU05's
  microphone when the AU05 is active, the system default input otherwise.
  Today "auto" means the AU05 mic only and fails without the receiver
  (`voice.rs`), so the Siri button's dictation would not work out of the
  box. The other voice settings (`silence_dbfs`, `normalize`, `prompt`) stay
  shared. Per-device voice tuning is left for later.

### Proposed default Siri Remote layout (my call, for the user to review)

| Control | tap | double | hold |
|---|---|---|---|
| siri | — | voice_toggle | voice (push-to-talk) |
| select | voice_submit | — | voice_submit |
| back | Escape | — | — |
| up / down | Up / Down | — | — |
| left / right | Left / Right | — | — |
| play_pause | orca_next | voice_deliver_toggle | — |
| tv | Shift+Tab (Claude Code mode) | — | — |
| volume_up / volume_down / mute | VolumeUp / VolumeDown / Mute (passed through) | — | — |
| power | none | — | — |

### API (additive)

- `Status` gains `device: Option<DeviceInfo>`: id, name, capabilities,
  control names, and whether the choice is automatic. It also gains
  `devices: Vec<KnownDevice>`: id, name, set up, present, active.
- `connected` and `battery` describe whichever device is active (my call).
  Older menus and extensions treat `connected == false` as "nothing
  plugged in" and hide the session list, so leaving `connected` false while
  a remote is active would break them. The cost is that old menus call the
  remote "Keypad". The AU05 receiver counts as connected when it is present,
  as today. The AU05-only fields (`receiver_firmware`, `key_unit_firmware`,
  `key_unit_online`, `mode`, `lights`, `lighting_mode`, …) are filled only
  for the AU05.
- New requests: list devices, and use a device (by id or "auto").
- New events for any device's controls and gestures carry the control as a
  string, plus a device-changed event. `Event::Button` and `Event::Gesture`
  keep being emitted for the AU05 only, so older clients keep working. The
  builder decides the exact shape within these rules.
- `docs/API.md` documents all of it.

### CLI

- `agentally device list` shows the supported devices, which are set up and
  present, and which is active.
- `agentally device use <id|auto>` switches. A device that isn't set up runs
  its first-time steps (below) instead.
- `agentally device` and `agentally device set …` stay the AU05's on-device
  settings. On other devices they say there's nothing to set.
- `agentally setup` asks which device the first time if more than one is
  present. The press test asks for a press on that device's main control.
  Setup for a second device runs only that device's steps, not hooks or
  speech-to-text again.
- `agentally status` and `check` show the active device and only the checks
  that apply to it.

### Menus (GNOME extension, Linux tray, macOS menu bar, kept in step)

- The header names the device: "Siri Remote: battery 80%" instead of
  "Keypad: battery 80%". The "no receiver" wording becomes "<device> not
  connected", or "No device" when nothing is set up.
- A **Device** submenu lists Automatic plus every set-up device, with a mark
  on the active one, and present or absent shown. Choosing one switches.
  Devices present but not set up show "Set up…", which opens setup for that
  device.
- Light-related items appear only for devices with lights.
- `view.rs` stays pure and unit-tested. The GNOME extension follows by hand.

### First-time setup of a device

- Linux: the udev rules for all supported devices ship in the package (and
  in `install.sh`), so there is nothing per-device to install as root.
  Bluetooth pairing is the user's job, done in the desktop's Bluetooth
  settings, and setup says so. Exception: the Siri Remote on Linux, which
  the desktop cannot pair; `agentally device setup siri_remote` pairs it
  through BlueZ with a Just Works agent while the user holds Back + Volume
  Up.
- macOS: setup checks the Input Monitoring permission for Bluetooth input
  devices and asks for it once. The Siri Remote is again the exception:
  `agentally device setup siri_remote` pairs it through CoreBluetooth
  (Bluetooth permission) while the user holds Back + Volume Up.
- Then a press test on that device. The device is marked set up.

## Order of work

1. **Find out what the Siri Remote sends.** Pair it with this Linux machine
   and with the Mac. Record the evdev and HID reports for every button and
   ring direction. Check that each button reaches the host and that a grab or
   seize stops it reaching the desktop. Note how often the wake press leaks
   after the remote sleeps. Save the recordings as fixtures.
   Also on Linux, try [The1TrueJoe/siri-remote](https://github.com/The1TrueJoe/siri-remote)
   (Rust, talks to the remote over BLE through BlueZ: buttons, touchpad,
   battery, microphone as 16 kHz mono) against the A2540. Check whether its
   buttons, ring and microphone work on this model, how well the audio keeps
   up at the default connection interval, and its license. If it works, the
   Linux Siri Remote driver may be built on it instead of evdev, so the
   microphone and touchpad can come later without a new driver. Bring the
   result back to the user before step 4. If
   some buttons don't reach the host on one system, bring that back to the
   user before step 4.
2. Add the device boundary and move the AU05 behind it, with no visible
   change. The AU05 fixture replays and every existing test pass unchanged.
3. Device selection, the config shape, the API additions, the CLI, and the
   menus.
4. The generic input driver and the Siri Remote table, with the default
   layout and docs.
5. Later: the Xiaomi remote (a table for the generic driver) and the
   PicoKey, once each is in hand.

## Later (recorded, not designed here)

- **Xiaomi Remote 2 Pro.** Its keys are standard HID over Bluetooth Low
  Energy, so it is expected to need only a table. Its own microphone (the
  ATVV GATT service, IMA ADPCM) is a later voice-source feature.
- **PicoKey.** The user describes it as laid out like the AU05: a knob, keys
  labelled push-to-talk, yes and no, and a microphone. It connects by USB or
  a 2.4 GHz receiver, and its vendor app runs on macOS and Windows. It may
  share the AU05's protocol (possibly the same maker) or need reverse
  engineering for lights. Decide once it can be captured. (Done: keys and
  knob over USB, no lights; see `2026-12-22-picokey-design.md`.)
- **Siri Remote touchpad swipes.** On macOS this needs the private
  MultitouchSupport framework. On Linux it is unknown.
- **Device microphones as a voice source.** Siri Remote on Linux: possibly
  through the library tried in step 1 (Opus over a vendor HID report, sent
  only while Siri is held). On macOS no public API exists. The known ways
  (PacketLogger capture as root, a debugger on the Bluetooth daemon with SIP
  off) are not to be shipped.

## Left to the builder

- Exact Rust types and module layout for the driver interface and control ids.
- The exact shape of the new API messages, within the rules above.
- How "set up" and "last used" are stored in the state directory.
- How udev rules match Bluetooth devices, and how the Siri Remote is found
  on each system.
- The wording of new CLI output and menu items, in the project's style.
