# vibekey: open driver for the Ulanzi AU05 Vibe Key

The [Ulanzi AU05 Vibe Key](https://www.ulanzi.com/products/au05-vibe-key-ai-voice-input-keypad-i018)
is a wireless three-key, one-knob keypad with a microphone, sold for driving
AI coding agents. vibekey runs it without Ulanzi Studio: a small daemon owns
the USB receiver, shows your agents' state on the keypad's LEDs, turns key
presses into actions, and dictates speech into the agent that needs you.

Linux works today (tested on Ubuntu with GNOME on Wayland); a macOS port is
planned. Unaffiliated with Ulanzi; see [Licence and notices](#licence-and-notices).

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
  elsewhere; a small GNOME Shell extension reports the focused app.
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

    sudo -A install -m 0644 packaging/linux/70-vibekey.rules /etc/udev/rules.d/
    sudo -A udevadm control --reload-rules
    sudo -A udevadm trigger --subsystem-match=hidraw --subsystem-match=input --action=change
    packaging/linux/install.sh         # build, install to ~/.local/bin, start the user service
    packaging/linux/whisper-setup.sh   # local speech-to-text server for voice input
    vibekey hooks install              # Claude Code hooks → LEDs (`vibekey hooks uninstall` removes them)
    packaging/linux/check.sh           # read-only checks: service, udev, device, keys, voice
    packaging/gnome-shell/install.sh   # optional: per-application profiles on GNOME (log out and in once)

The udev rule gives your desktop session access to the receiver, its input
devices and `/dev/uinput`. Quit Ulanzi Studio on the same machine first; it
and vibekey fight over the device. `vibekey config init` writes the commented
defaults to `~/.config/vibekey/config.toml`.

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

## Socket protocol

`$XDG_RUNTIME_DIR/vibekey/vibekeyd.sock`, one JSON object per line.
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
