# vibekey: open driver for the Ulanzi AU05 Vibe Key

The [Ulanzi AU05 Vibe Key](https://www.ulanzi.com/products/au05-vibe-key-ai-voice-input-keypad-i018)
is a wireless three-key, one-knob keypad with a microphone, sold for driving
AI coding agents. vibekey runs it without Ulanzi Studio: a small daemon owns
the USB receiver, shows your agents' state on the keypad's LEDs, turns key
presses into actions, and dictates speech into the agent that needs you.

Works on Linux (tested on Ubuntu with GNOME on Wayland) and macOS (tested on
an M1 Mac mini with macOS 27). Unaffiliated with Ulanzi; see [Licence and notices](#licence-and-notices).

## What it does

- **Agent state on the LEDs.** Claude Code hooks (and any agent running in
  [Orca](https://www.greptile.com/grepository/stablyai/orca/docs/agent-integrations-and-hooks),
  polled through its CLI) report working, waiting, done and error; the LEDs
  show the most urgent state across all sessions ([docs/LIGHTS.md](docs/LIGHTS.md)).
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
- **Moves between computers.** Put the receiver on a KVM switch and run
  vibekey on each machine: the one that gets it takes over by itself.
- **Plays nice with the firmware.** After 5 idle minutes the keys go back to
  the firmware so the key unit can sleep; the next press wakes vibekey and
  still counts. Stopping the daemon restores your own LED settings.

## Default controls

| Control | Tap | Double tap | Hold | Turn |
| --- | --- | --- | --- | --- |
| Top key | – | Hands-free dictation on/off | Push-to-talk dictation | |
| Middle key | Enter (submits the last dictation in its Orca terminal) | – | Enter | |
| Bottom key | Escape | – | – | |
| Knob | Show the next agent that needs you in Orca | Switch dictation between Orca and typing | – | Up / Down; pressed: Page Up / Page Down |

Any key press also marks finished turns as seen.

## Install (Linux)

Needs Rust (cargo), and for voice input git, cmake and a C++ compiler.
Either way, quit Ulanzi Studio on the same machine first.

**From a checkout, one step** (asks for your password once, for the udev rule):

    packaging/linux/setup.sh           # udev rule, daemon + CLI, Claude Code hooks,
                                       # GNOME extension, local speech-to-text, checks

`--no-voice`, `--no-hooks` and `--no-gnome` skip those parts; running it again
updates everything. After a first install of the GNOME extension, log out and
back in once.

**As a Debian/Ubuntu package:**

    packaging/debian/build-deb.sh      # -> target/debian/vibekey_<version>_<arch>.deb
                                       # (or download vibekey-deb from a CI run)
    sudo apt install ./target/debian/vibekey_*.deb
    systemctl --user daemon-reload && systemctl --user start vibekeyd
    /usr/share/vibekey/whisper-setup.sh   # optional: local speech-to-text
    vibekey hooks install                 # optional: Claude Code hooks → LEDs
    /usr/share/vibekey/check.sh

The package enables the daemon for every user at login and ships the GNOME
extension system-wide. Don't mix it with a `setup.sh` install: the per-user
service from `setup.sh` takes precedence over the package's.

**By hand:** `packaging/linux/install.sh` builds and installs the daemon; the
udev rule steps are at the top of that script.

The udev rule gives your desktop session access to the receiver, its input
devices and `/dev/uinput`. Ulanzi Studio and vibekey fight over the device,
hence quitting Studio first. `vibekey config init` writes the commented
defaults to `~/.config/vibekey/config.toml`.

## Install (macOS)

Needs the Xcode command line tools (`xcode-select --install`) and Rust (cargo).

    packaging/macos/install.sh         # ~/Applications/Vibekey.app, login agent,
                                       # ~/.local/bin/vibekey, Claude Code hooks
    packaging/macos/whisper-setup.sh   # optional: local speech-to-text (Metal)
    packaging/macos/check.sh

Run it in a terminal on the Mac's own desktop. macOS asks for two permissions,
both for Vibekey:

- **Accessibility**, called **Device Control and Data Access** in macOS 27
  (System Settings > Privacy & Security): key actions and typed dictation.
- **Microphone**, at the first dictation.

Running the installer again updates everything; the app is signed with a
certificate made on your Mac, so the permissions survive updates. The log is
`~/Library/Logs/vibekey/vibekeyd.log`.

Ulanzi Studio can stay installed, but not running: if it is open when vibekey
starts, vibekey asks you to quit it and carries on once it has closed. Studio
opened later finds the keypad in use.

## Everyday use

Everyday commands: `vibekey status`, `vibekey monitor` (live events),
`vibekey sessions`, `vibekey keys`, `vibekey voice deliver [type|orca]`.

## Documentation

- [docs/CONFIG.md](docs/CONFIG.md): bindings, gestures, macros, LED patterns, hook mapping, Orca, timings
- [docs/LIGHTS.md](docs/LIGHTS.md): every agent state, what it looks like and what sets it
- [docs/VOICE.md](docs/VOICE.md): dictation, delivery choices, speech models measured
- [docs/PROTOCOL.md](docs/PROTOCOL.md): the vendor protocol, with the evidence for each claim
- [docs/PLAN.md](docs/PLAN.md): design and phased plan, with status
- [docs/PUBLISHING.md](docs/PUBLISHING.md), [docs/phase0-report.md](docs/phase0-report.md)

## Layout

| Path | What |
| --- | --- |
| `crates/vibekey-proto` | Vendor-channel codec: TEA, frames, key table, lighting, status (from HaloKey) |
| `crates/vibekey-hid` | hidapi transport for the vendor channel and the standard interface (from HaloKey) |
| `crates/vibekey-api` | JSON-lines socket protocol shared by daemon and clients |
| `crates/vibekey-config` | Config file: built-in defaults (`default.toml`), parsing and validation |
| `crates/vibekeyd` | Daemon: owns the receiver, vendor mode, idle handoff, gestures, key actions, voice input, agent sessions, LEDs, socket server |
| `crates/vibekey` | CLI client: `status`, `monitor`, `sessions`, `keys`, `voice`, `hooks`, `config` and more (`vibekey --help`) |
| `tools/` | Python capture and test tools used for protocol discovery |
| `fixtures/` | Decrypted captures from our unit, replayed by the tests |
| `packaging/linux/` | udev rule, systemd user units, install and check scripts, local whisper.cpp setup |
| `packaging/macos/` | App bundle and signing, login agent, install and check scripts, local whisper.cpp setup |

## Socket protocol

`$XDG_RUNTIME_DIR/vibekey/vibekeyd.sock` (macOS:
`~/Library/Application Support/vibekey/vibekeyd.sock`), one JSON object per line.
Requests: `{"cmd":"ping"}`, `{"cmd":"status"}`, `{"cmd":"subscribe"}`,
`{"cmd":"sessions"}`,
`{"cmd":"hook","agent":"claude","event":"Stop","session_id":"…","cwd":"…","detail":"…"}`
(mapped by the config's `[hooks.<agent>]` table),
`{"cmd":"session.update","source":"claude","id":"…","state":"waiting","cwd":"…"}`
(states: waiting, error, listening, working, done, idle; `cwd` optional) and
`{"cmd":"session.end","source":"claude","id":"…"}` and
`{"cmd":"voice.deliver","mode":"orca"}` (type, orca, command, default).
Events after `subscribe` (preceded by the current device and battery state):

    {"type":"event","t_ms":…,"event":{"kind":"button","button":"key1","pressed":true}}
    {"type":"event","t_ms":…,"event":{"kind":"knob","delta":-1}}
    {"type":"event","t_ms":…,"event":{"kind":"battery","battery":{"millivolts":4105,"percent":100,"charging":true}}}
    {"type":"event","t_ms":…,"event":{"kind":"device","connected":true,"key_unit_online":true,"mode":"vendor"}}
    {"type":"event","t_ms":…,"event":{"kind":"agent","state":"done"}}
    {"type":"event","t_ms":…,"event":{"kind":"gesture","control":"key2","gesture":"tap"}}
    {"type":"event","t_ms":…,"event":{"kind":"voice","state":"delivered","detail":"run the tests"}}
    {"type":"event","t_ms":…,"event":{"kind":"voice_deliver","mode":"orca"}}

Buttons: `key1` (top), `key2` (middle), `key3` (bottom), `knob` (press).

## Licence and notices

MIT; see `LICENSE`. `crates/vibekey-proto` and `crates/vibekey-hid` are derived
from [HaloKey](https://github.com/jiangzhuo/halokey) (MIT); see
`THIRD_PARTY_NOTICES.md`.

- **Unofficial.** Not made, endorsed or supported by Ulanzi. "Ulanzi", "Vibe
  Key", "AU05" and "Ulanzi Studio" are trademarks of their owners, used here
  only to say which device this works with.
- **Reverse engineered for interoperability**, so a device you own works
  without the vendor app. No Ulanzi source code, binaries or assets are
  included. The fixed TEA key the device protocol uses is a protocol constant,
  the same for every unit, and is published in `crates/vibekey-proto` as in
  other open AU05 tools. If you are a rights holder and object to something
  here, open an issue.
- **Tested with** receiver and key unit firmware 4.6.3. Firmware updates and
  pairing stay with Ulanzi Studio; vibekey never sends firmware frames.
