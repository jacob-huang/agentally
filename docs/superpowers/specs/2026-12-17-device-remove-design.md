# Removing a device (design)

Approved 2026-12-17. Small change; this is the short design.

## Why

A device can move to another computer: today that means unpairing it by hand
(`bluetoothctl remove`, or Forget This Device in the Mac's Bluetooth
settings) and leaves agentally on the old computer listing it as "set up, not
connected" forever, waiting for it if it was chosen. Removing a device makes
the move a supported step, and agentally stops holding on to a device that
left.

## Scope

- One user, one active device, and **one device per device type** on a
  computer (one AU05, one Siri Remote). Two people or two devices active at
  once is out of scope (decided 2026-12-17).
- Covers the two devices with drivers: `au05` and `siri_remote`.

## Device lifecycle (one device type on one computer)

```
                       device setup  /  "Set up …" in the menu
   ┌──────────────┐ ───────────────────────────────────────► ┌───────────────────────┐
   │  NOT SET UP  │                                          │      SETTING UP       │
   │              │ ◄─────────────────────────────────────── │  pair → wait for one  │
   └──────────────┘   no press, failure, Ctrl-C              │  press (made active   │
      ▲       ▲       (previous device made active again)    │  for the press test)  │
      │       │                                              └───────────┬───────────┘
      │       │                                                          │ first press
      │       │                                                          ▼
      │       │        device remove / "Remove …"          ┌───────────────────────────┐
      │       └─────────────────────────────────────────── │          SET UP           │
      │                                                    │  connected ⇄ not connected│
      │   unpaired in Bluetooth settings                   │  (wake/sleep, range, USB) │
      └─────────────────────────────────────────────────── │  active ⇄ inactive        │
          (Linux: noticed automatically;                   │  (device use, Automatic)  │
           macOS: use Remove)                              └───────────────────────────┘
```

- At most one device is active, and it must be Set up. The one exception:
  during Setting up the device is made active briefly so the press test can
  catch its first press.
- Connected and active are independent: a chosen device can be active while
  not connected (agentally waits for it). With Automatic, agentally uses the
  last device you used if it's connected, otherwise another connected device
  that is set up.
- Leaving Set up (Remove or the automatic cleanup) first makes the device
  inactive: agentally switches to another set-up device, or to Automatic.
- One unit per type: setting up a different remote while one is paired asks
  to replace it. The old one is unpaired, and the type goes through Setting
  up with the new unit. Its layout (`[devices.siri_remote.*]`) stays.
- AU05: Setting up is `agentally setup`'s press test (no pairing). The
  unpaired transition does not apply.

## Design

### Remove

`agentally device remove <au05|siri_remote>`, and **Remove <device name>…**
in the Device submenu of all three menus (GNOME extension, tray, macOS menu
bar). The menu item shows for every set-up device that has a driver. Like
**Set up …**, it opens a terminal (`--window`), because it asks for
confirmation.

1. Confirm: "Remove the Apple TV Siri Remote from this computer? It stops
   working here until you set it up again. [y/N]" (`--yes` skips it; no TTY
   and no `--yes` is an error).
2. If the device is active, the daemon switches to another set-up device
   (most recent first) or to Automatic. On macOS releasing the remote clears
   its key mapping, so macOS gets its buttons back.
3. Unpair the remote:
   - Linux: BlueZ `Adapter1.RemoveDevice` on the paired remote's object
     (modalias `bluetooth:v004Cp0314`), with `NoAutoStart` like every
     other BlueZ call.
   - macOS: there is no public API to unpair. agentally opens Bluetooth
     settings (`x-apple.systempreferences:com.apple.BluetoothSettings`),
     prints "Forget <name> there: click ⓘ next to it, then Forget This
     Device." (`<name>` is how macOS lists the remote, its serial number),
     and waits up to 2 minutes until macOS no longer lists it as paired. It
     polls `system_profiler SPBluetoothDataType -json` for vendor 0x004C,
     product 0x0314 (to be confirmed on hardware). Past the 2 minutes it
     says the remote is still paired and exits non-zero, leaving the device
     set up.
   - If the remote is not paired on this computer, this step is skipped.
4. Take the device off the set-up list (`devices.json`). The menus then
   offer **Set up …** for it again.
5. End with: "On the other computer: agentally device setup siri_remote, or
   Set up Apple TV Siri Remote… in its menu."

AU05: steps 1, 2 and 4 only. Removing the last set-up device is refused:
"agentally needs a device that is set up; set up another one first."

### One remote per computer

With a remote already paired, `agentally device setup siri_remote` prints
"A remote is already paired (<name>): press any button on it. To set up a
different remote instead, put that one in pairing mode." It then waits for
either:

- a press from the paired remote: done, as today (it is marked set up);
- a pairing-mode advertisement whose identity address (bytes 6–11 of the
  Apple data, `07 0d 02 14 03 02 <address> …`) is not the paired remote's:
  "Replace the paired remote <name> with this one? [y/N]". On yes it unpairs
  the old one, pairs the new one and runs the press test. On no, setup ends
  and nothing changes.

On macOS the paired remote's identity is not visible to the CLI, so there
setup keeps today's flow. Replacing a remote on macOS means Remove first.

### Automatic cleanup (Linux)

When BlueZ answers (`GetManagedObjects` succeeds) and lists no paired remote,
the Siri Remote goes back to "not set up". If it was active, agentally
switches as in Remove step 2 first. The daemon logs one line and announces
the change, so the menus update at once. If BlueZ does not answer (Bluetooth
off, bluetoothd restarting), nothing changes. macOS cannot see Bluetooth
pairings cheaply enough for the daemon, so there it stays manual (Remove).

### API (additive)

- Request `device.remove` (`{"cmd":"device.remove","device":"<id>"}`). The
  daemon does steps 2 and 4 (and on Linux the unpairing, so the CLI needs no
  BlueZ code of its own for it), and replies like `device.use`. The macOS
  System Settings wait stays in the CLI, which sends `device.remove` once the
  remote is no longer listed.
- After Remove or the cleanup, the daemon publishes the status, then the
  existing `active_device` event, as it already does when a device gets
  marked set up. All three menus re-read the status on that event, so they
  refresh without waiting for their 30 s poll, and no new event kind is
  needed.
- docs/API.md documents both. CHANGELOG gets lines under `## Unreleased`.

## Approaches considered

- **Unpair on macOS with Apple's private IOBluetooth call** (what `blueutil`
  does): rejected, because it can break with any macOS update.
- **A separate "not paired" state** shown in the menus: rejected, because it
  adds a state for the user to deal with when "not set up" already leads to
  the right next step (Set up …).
- **Remove only, without automatic cleanup**: rejected as less friendly.
  Forgetting the remote in GNOME's Bluetooth settings is common, and the
  stale entry would linger.

## Left to the builder

Where in the daemon the unmarking and switching live (`selection.rs` /
`device.rs`), and how the CLI's macOS wait is tested (a fake for the
`system_profiler` reader).
