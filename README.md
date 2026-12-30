# Agentally: your AI coding agents on a keypad

Agentally keeps an eye on your AI coding agents (Claude Code, Codex, pi,
Gemini CLI, Qwen Code, Factory Droid, Copilot CLI, opencode and anything
running in Orca) and puts their state where you can see and act on
it: on the LEDs of a small keypad and in the top bar (GNOME), the tray
(KDE Plasma, Cinnamon, XFCE) or the menu bar (macOS). The knob takes
you to the agent that needs you, a key dictates to it, another submits.

It drives the [Ulanzi Vibekey AU05](https://www.ulanzi.com/products/au05-vibe-key-ai-voice-input-keypad-i018)
keypad (sold as the Vibe Key): three keys, a knob and a microphone,
wireless. Agentally runs it without Ulanzi Studio: a small daemon owns the
USB receiver, shows the agents' state on the LEDs, turns key presses into
actions, and dictates speech into the agent that needs you.

Works on Linux (tested on Ubuntu with GNOME on Wayland) and macOS (tested on
an M1 Mac mini with macOS 27). An unofficial project, not affiliated with
Ulanzi; see [Licence and notices](#licence-and-notices). Called vibekey
before 0.3.0; updating moves everything to the new name.

![The GNOME top bar with four agents: Claude Code waiting (amber circle 1), Codex working (blue square 2), Claude Code done (green circle 3) and pi working (blue triangle 4); the open menu names the active Apple TV Siri Remote and its battery, lists the agents with their folders and how long ago each changed, then the legend, agentally's version, Configure with Claude Code…, Coding agent, Dictation: types at the cursor, the Device submenu open (Automatic, Ulanzi Vibekey AU05 not connected, Apple TV Siri Remote checked, then Remove Ulanzi Vibekey AU05… and Remove Apple TV Siri Remote…), Show settings… and Quit agentally](docs/screenshots/linux-gnome.png)

The GNOME top bar with made-up agents. The macOS menu bar and the tray on
KDE Plasma, Cinnamon, XFCE and other Linux desktops show the same marks and
menu.

## What it does

- **Agent state on the LEDs.** Hooks in Claude Code, Codex, Gemini CLI,
  Qwen Code, Factory Droid and GitHub Copilot CLI, a pi extension, an
  opencode plugin (and any agent running in
  [Orca](https://github.com/stablyai/orca),
  polled through its CLI) report working, waiting, done and error; the LEDs
  show the most urgent state across all sessions ([what the lights
  mean](#what-the-lights-mean)).
- **Voice input.** Hold the top key and speak; local whisper.cpp transcribes
  and the text is typed at the cursor, pasted, or sent straight to the waiting
  agent's Orca terminal ([docs/VOICE.md](docs/VOICE.md)).
- **Your bindings, on the host.** Tap, double tap and hold on each key, knob
  turns with and without the knob pressed, shortcuts, commands and macros, all
  from one TOML file that reloads live ([docs/CONFIG.md](docs/CONFIG.md)). The
  on-device key table is read, never written.
- **Per-application profiles.** Different bindings while a given app has
  the focus, e.g. the knob switches browser tabs in Firefox and scrolls
  elsewhere. macOS needs nothing extra; on GNOME a small Shell extension
  reports the focused app.
- **Agents in the top bar (GNOME), the tray (other Linux desktops) and the
  menu bar (macOS).** One mark per
  agent, in fixed order by its ID: the shape says which agent (circle Claude Code, square Codex,
  triangle pi, diamond other), the colour its state (amber waiting, red
  error, blue working, green done, grey idle), and the ID (1–9, then A–Z,
  then a–z) sits inside it. The menu shows the keypad's
  battery and every agent with why it is in its state and how long ago
  ("asks to run Bash · just now", "went quiet while working · 31 min ago"),
  so a missed or stale report stands out; a click brings the agent to the front: its Orca
  terminal, or else the window it runs in (on macOS, in Terminal and
  iTerm2, also its tab; macOS asks once to let Agentally control them).
  "Hide until next login" in the tray and menu-bar menus removes the icons
  and leaves agentally running; "Quit agentally" in every menu (or
  `agentally stop`) stops agentallyd and the speech-to-text server until
  the next login, and the keypad goes back to its own keys. `agentally
  start` or, on Linux, "Agentally" in the app list starts it again.
  Trays fit one square icon per program, so on KDE Plasma, Cinnamon, XFCE
  and other desktops with tray icons each agent gets its own icon (up to
  six, then "+N"); a left click brings the agent to the front, as its line
  in the menu does, and a right click opens the menu (on Xubuntu, whose
  tray is set to open menus first, a left click opens it). Outside Orca
  that is the window it runs in: on KDE Plasma through KWin, on Sway and
  Hyprland through their own IPC, on X11 desktops (Cinnamon, XFCE,
  MATE...) through the window manager; not yet on other Wayland desktops.
  Sway and Hyprland do not run the login autostart: add
  `exec agentally-tray` to the Sway config or `exec-once = agentally-tray`
  to Hyprland's (`agentally setup` says so). Sway's own bar shows no tray
  menus; Waybar does.
- **Moves between computers.** Put the receiver on a KVM switch and run
  agentally on each machine: the one that gets it takes over by itself.
- **Keypad settings.** Noise reduction, standby and sleep delays, lights
  mode and brightness, from `agentally device`.
- **Plays nice with the firmware.** After 5 idle minutes the keys go back to
  the firmware so the key unit can sleep; the next press wakes agentally and
  still counts. Stopping the daemon restores your own LED settings.

## Devices

- **Ulanzi Vibekey AU05 keypad**: supported, everything on this page.
- **Apple TV Siri Remote (2nd generation)**: supported on Linux and macOS, see
  below. Findings: [docs/devices/SIRI_REMOTE.md](docs/devices/SIRI_REMOTE.md).
- **SikaiCase PicoKey** (wired, or wireless through its 2.4 GHz receiver): supported
  on Linux and macOS, see below.
  Findings: [docs/devices/PICOKEY.md](docs/devices/PICOKEY.md).

`agentally device list` shows the devices, `agentally device use <id|auto>`
chooses one (automatic is the default), and the menus' **Device** submenu
switches between the devices set up and offers to set up the others
(**Set up Apple TV Siri Remote…**). Each device has its own bindings under
`[devices.<id>]` ([docs/CONFIG.md](docs/CONFIG.md#devices)); with only a
keypad nothing else changes.

### Apple TV Siri Remote

Run `agentally device setup siri_remote` (or **Set up Apple TV Siri Remote…** in the
Device menu). Hold Back (‹) and Volume Up for about 5 seconds, close to the
computer, until it pairs; keep an Apple TV that knows the remote unplugged,
or it takes the remote back. The remote counts as set up after its first
press (setup asks for a tap on the Siri button, which does nothing by
default). On macOS, allow Input Monitoring and Bluetooth for Agentally when
asked. On macOS agentally takes the remote's buttons away from macOS only
while it is the active device, and gives them back when you switch.

| Button | Does |
| --- | --- |
| Siri: hold / double tap | Voice input / toggle voice input |
| Select | Submit: Return after the dictation text |
| Back | Escape (also cancels voice input) |
| Ring up, down, left, right | Arrow keys |
| Play/Pause: tap / double tap | Show the most urgent agent in Orca / switch dictation between typing and Orca |
| TV | Shift+Tab |
| Volume and mute | Volume and mute |

The Apple TV Siri Remote has no lights. Change any of this under
`[devices.siri_remote]` ([docs/CONFIG.md](docs/CONFIG.md#devices)).

### SikaiCase PicoKey

Plug the PicoKey in with its USB cable (the wireless PicoKey's wired mode
too), or plug in the wireless PicoKey's 2.4 GHz receiver, and run `agentally device setup
picokey` (or **Set up SikaiCase PicoKey…** in the Device menu). It counts as
set up after its first press (setup asks for a tap on push-to-talk, which
does nothing by default). On macOS, allow Input Monitoring for Agentally when
asked. While it is the active device agentally keeps its keys from the
desktop, and gives them back when you switch or stop agentally.

| Control | Does |
| --- | --- |
| Push-to-talk: hold / double tap | Voice input / toggle voice input |
| Yes | Submit: Return after the dictation text |
| No | Escape (also cancels voice input) |
| Knob: press / double press | Show the most urgent agent in Orca, then the next / switch dictation between typing and Orca |
| Knob: turn / turn while pressed | Up and Down (menu options, history) / Page Up and Page Down |

The PicoKey has no lights agentally can drive. agentally recognises its
factory key settings only, so leave the keys as they are in its own app.
Change any of this under `[devices.picokey]`
([docs/CONFIG.md](docs/CONFIG.md#devices)).

### Moving a device to another computer

A remote pairs with one computer at a time. Run `agentally device remove
siri_remote` (or **Remove Apple TV Siri Remote…** in the Device menu) on the
computer it is set up on: after you confirm, agentally unpairs it and
switches to another device. On macOS it opens Bluetooth settings instead:
forget the remote there (ⓘ next to it, then Forget This Device), and
agentally finishes once macOS no longer lists it, or when you press Enter.
Then run `agentally device setup siri_remote` on the other computer.
On Linux, a remote unpaired elsewhere (Bluetooth settings, `bluetoothctl
remove`) is no longer listed as set up either, and agentally switches to
another device.
`agentally device remove au05`, while another device is set up, only stops
agentally driving the AU05 here: there is nothing to unpair, and its
receiver can stay plugged in.

## What the lights mean

Most urgent first:

| What you see | Meaning |
| --- | --- |
| All lights solid | Listening: voice input is recording or transcribing |
| Middle and bottom keys and knob breathing | Waiting: an agent needs approval or an answer |
| Bottom key solid, knob breathing | Error: a turn failed |
| Knob breathing | Working |
| Middle key and knob solid | Done, and you haven't looked yet |
| Knob solid, then dark after a few seconds | Idle |

With several agents, the most urgent state shows. The top key's light stays
off while agentally drives the keypad, so "all lights" means the middle key,
the bottom key and the knob. Every pattern, and its brightness and
breathing speed, can be changed in the config;
details in [docs/LIGHTS.md](docs/LIGHTS.md).

## Default controls

| Control | Tap | Double tap | Hold | Turn |
| --- | --- | --- | --- | --- |
| Top key | – | Hands-free dictation on/off | Push-to-talk dictation | |
| Middle key | Enter (submits the last dictation in its Orca terminal) | – | Enter | |
| Bottom key | Escape | – | – | |
| Knob | Show the next agent that needs you in Orca | Switch dictation between Orca and typing | – | Up / Down; pressed: Page Up / Page Down |

Any key press also marks finished turns as seen.

## Change it by asking your agent

Everything above can be changed: what each key, gesture and knob turn does,
the light patterns, voice input, bindings per application. Paste this into
Claude Code, Codex or any other coding agent, and add what you want:

    Run `agentally config guide` and help me set up my Ulanzi Vibekey AU05 keypad.

For example "…: make the bottom key press Ctrl+C" or "…: dim the lights
while agents work". `agentally config guide` tells the agent how
agentally's config works, how to check its edits and when to ask you
first, and shows your current setup. The agent edits one file,
`~/.config/agentally/config.toml`, which agentallyd applies within a second;
a mistake is reported and changes nothing.

The top-bar, tray and menu-bar menus do this for you: **Configure with
Claude Code…** opens your coding agent in a terminal with a first message
that has it list what you can change and ask what you want (**Coding
agent** picks Claude Code, Codex, pi, Gemini CLI or Qwen Code; without
one, the default is the agent you used last; `[coding_agents]` in the
config picks the model it runs with, and a stronger one for fixing).
**Dictation: …** says where dictation goes and switches it between typing
at the cursor and the waiting agent in Orca. **Show settings…** shows
what every key, gesture, light and voice setting does now, in words, with
your own changes marked; so does `agentally config summary`. By hand:
`agentally config edit` and [docs/CONFIG.md](docs/CONFIG.md).

## When something is wrong

The menus list what agentally sees wrong, such as a config file it could
not apply, key actions without permission, or an agent whose hooks stay
silent while Orca sees it work, with **Fix with Claude Code…** below.
That, or `agentally fix` (add what you noticed, e.g. `agentally fix the
lights ignore Codex`), opens your coding agent asked to do the job, not
just report: find the root cause from agentally's checks, status and log,
tell you what it found and what it would change, wait for your OK, then
apply the fix and check that it worked. `agentally check` lists the
checks itself, and `agentally hooks status` shows when each agent's hooks
last reported.

## Install

On Ubuntu/Debian (x86-64) or macOS (Apple silicon), in a terminal on the
machine's own desktop:

    curl -fsSL https://raw.githubusercontent.com/jacob-huang/agentally/main/install.sh | sh

This installs the latest release with everything in it (nothing is compiled),
starts it at login, adds the hooks (or plugin) of each agent above that is
installed for you and the GNOME extension where they apply, downloads a speech model (about 490 MB) and runs the checks.
Then it asks you to tap the keypad's top key, which proves the keypad,
its radio link and the receiver work. If a check fails, it offers to open
your coding agent to find the cause and fix it with you (`agentally fix`);
on a first setup it offers to open it to set up the keys with you
(`agentally config agent`). Running it again (`agentally setup`) is safe.

- **Options** go after `sh -s --`: `--no-voice`, `--no-hooks`, `--no-gnome`,
  `--model base.en`, `--version 0.2.0`.
- **Ulanzi Studio** and agentally want the same receiver: quit Studio first.
- **Codex** runs new hooks only once you trust them: after setup, type
  `/hooks` in Codex and trust the agentally entries (once).

**Linux** asks for your password once, for the package. After the first
install on GNOME, log out and back in to start the extension; updates
show in the top bar by themselves.

**macOS** asks for two permissions, both for Agentally:

- **Accessibility**, called **Device Control and Data Access** in macOS 27
  (System Settings > Privacy & Security): key actions and typed dictation, and
  on macOS 26 also keeping wake presses off the desktop. The installer waits
  for it, and agentallyd restarts by itself once it is allowed.
- **Microphone**, at the first dictation.

The app is signed with a certificate made on your Mac, so the permissions
survive updates. Studio can stay installed, but not running: if it is open when
agentally starts, agentally asks you to quit it and carries on once it has closed.

### The .deb by itself

Download `agentally_<version>_amd64.deb` from the releases, then:

    sudo apt install ./agentally_*.deb
    agentally setup          # voice input, agent hooks, GNOME extension, checks

The daemon runs right after the first command; the second is optional and takes
the same options as above.

### Updates

agentally looks for a new release once a day and asks: Install, Later (tomorrow)
or Skip this version. Nothing is installed unless you choose Install; on Linux
it then asks for your password. By hand: `agentally update`. To turn the check
off, set `check = false` under `[updates]` in the config.

### From source, and removal

    ./install.sh --build         # in a checkout; needs Rust, git, cmake, a C++ compiler

    agentally uninstall          # asks first; --all also deletes settings and speech models

It removes agentally's hooks and plugins from every agent (other hooks
stay), the GNOME extension, the services, on macOS the app with its login
agents, signing keychain and permissions, and on Linux the package (asking
for your password). Settings stay in `~/.config/agentally` and speech models
in `~/.local/share/agentally` unless you add `--all`.

## Everyday use

Everyday commands: `agentally status`, `agentally check`, `agentally fix`, `agentally monitor` (live events),
`agentally sessions`, `agentally keys`, `agentally device`, `agentally voice deliver [type|orca]` (or **Dictation** in the menus).
If the keypad's lights stay dark while it works otherwise, run
`agentally fix-lights` before turning it off and on. Unplug its charging
cable first: with the cable in, the power switch does not turn it off.

### Keypad settings

`agentally device` shows the settings stored on the keypad itself;
`agentally device set <setting> <value>` changes one and reads it back:

| Setting | Values | On our unit |
| --- | --- | --- |
| `noise-reduction` | `on`, `off` (on cuts room noise about 16 dB) | off |
| `standby` | 10 s to 1 h, e.g. `300`, `5m` | 5 min |
| `sleep` | `never`, or 1 min to 24 h, e.g. `1h` (asleep: offline until a key press) | 1 h |
| `lights` | `active` (agent states), `on` (all solid), `off` | active |
| `brightness` | 0 to 20, every LED | 7 |

They live on the keypad, so they go with it to other computers and stay
after agentally stops. Standby and sleep only start once agentally has handed
the keys back to the firmware (after 5 idle minutes).

## Documentation

- [docs/CONFIG.md](docs/CONFIG.md): devices, bindings, gestures, macros, LED patterns, hook mapping, Orca, timings
- [docs/API.md](docs/API.md): the socket API for your own tools, status bars and agent integrations
- [docs/LIGHTS.md](docs/LIGHTS.md): every agent state, what it looks like and what sets it
- [docs/VOICE.md](docs/VOICE.md): dictation, delivery choices, speech models measured
- [docs/PROTOCOL.md](docs/PROTOCOL.md): the vendor protocol, with the evidence for each claim
- [docs/PLAN.md](docs/PLAN.md): design and phased plan, with status
- [docs/PUBLISHING.md](docs/PUBLISHING.md): what was checked before the repository went public

## Layout

| Path | What |
| --- | --- |
| `crates/agentally-proto` | Vendor-channel codec: TEA, frames, key table, lighting, status (from HaloKey) |
| `crates/agentally-hid` | hidapi transport for the vendor channel and the standard interface (from HaloKey) |
| `crates/agentally-api` | JSON-lines socket protocol shared by daemon and clients |
| `crates/agentally-config` | Config file: built-in defaults (`default.toml`), parsing and validation |
| `crates/agentallyd` | Daemon: owns the receiver, vendor mode, idle handoff, gestures, key actions, voice input, agent sessions, LEDs, socket server |
| `crates/agentally` | CLI client: `status`, `monitor`, `sessions`, `keys`, `voice`, `hooks`, `config` and more (`agentally --help`) |
| `crates/agentally-menubar` | Desktop indicators: the macOS menu bar (`agentally-menubar`, AppKit) and the Linux tray icons (`agentally-tray`, StatusNotifierItem); `packaging/gnome-shell` is the GNOME one |
| `tools/` | Python capture and test tools used for protocol discovery |
| `examples/waybar/` | A Waybar module on the socket API, with tests |
| `fixtures/` | Decrypted captures from our unit, replayed by the tests |
| `install.sh` | The one-line installer |
| `packaging/` | `.deb` and `Agentally.app` builds, the speech-to-text server build, services, `agentally setup` and `agentally check` |
| `tools/vm/` | Virtual machines (KDE Plasma, Cinnamon, XFCE) for testing the tray icons |

## Socket API

agentallyd serves a local JSON API on a Unix socket, the one its own menus
and the agent hooks use: status, sessions, live events (agent states, key
presses and gestures, battery) and session reports from any agent. Build a
status-bar module, a Stream Deck page or an integration for an agent we do
not cover on it: [docs/API.md](docs/API.md). Example: a Waybar module,
[examples/waybar](examples/waybar).

## Licence and notices

MIT; see `LICENSE`. `crates/agentally-proto` and `crates/agentally-hid` are derived
from [HaloKey](https://github.com/jiangzhuo/halokey) (MIT); see
`THIRD_PARTY_NOTICES.md`.

- **Unofficial.** Not made, endorsed or supported by Ulanzi. "Ulanzi", "Vibe
  Key", "AU05" and "Ulanzi Studio" are trademarks of their owners, used here
  only to say which device this works with.
- **Reverse engineered for interoperability**, so a device you own works
  without the vendor app. No Ulanzi source code, binaries or assets are
  included. The fixed TEA key the device protocol uses is a protocol constant,
  the same for every unit, and is published in `crates/agentally-proto` as in
  other open AU05 tools. If you are a rights holder and object to something
  here, open an issue.
- **Tested with** receiver and key unit firmware 4.6.3. Firmware updates and
  pairing stay with Ulanzi Studio; agentally never sends firmware frames.
