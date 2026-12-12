# vibekey: open driver for the Ulanzi AU05 Vibe Key

The [Ulanzi AU05 Vibe Key](https://www.ulanzi.com/products/au05-vibe-key-ai-voice-input-keypad-i018)
is a wireless three-key, one-knob keypad with a microphone, sold for driving
AI coding agents. vibekey runs it without Ulanzi Studio: a small daemon owns
the USB receiver, shows your agents' state on the keypad's LEDs, turns key
presses into actions, and dictates speech into the agent that needs you.

Works on Linux (tested on Ubuntu with GNOME on Wayland) and macOS (tested on
an M1 Mac mini with macOS 27). Unaffiliated with Ulanzi; see [Licence and notices](#licence-and-notices).

## What it does

- **Agent state on the LEDs.** Claude Code and Codex hooks, a pi extension (and any agent running in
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
- **Top-bar indicator on GNOME.** A dot in the colour of the most urgent
  agent state; its menu shows the keypad's battery and every agent, and a
  click brings an agent's Orca terminal to the front.
- **Moves between computers.** Put the receiver on a KVM switch and run
  vibekey on each machine: the one that gets it takes over by itself.
- **Keypad settings.** Noise reduction, standby and sleep delays, lights
  mode and brightness, from `vibekey device`.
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

## Install

On Ubuntu/Debian (x86-64) or macOS (Apple silicon), in a terminal on the
machine's own desktop:

    gh api repos/jacob-huang/vibekey/contents/install.sh -H 'Accept: application/vnd.github.raw' | sh

This installs the latest release with everything in it (nothing is compiled),
starts it at login, adds the Claude Code and Codex hooks, the pi extension and the GNOME extension where
they apply, downloads a speech model (about 490 MB) and runs the checks.
Running it again is safe.

- **GitHub CLI.** The repository is private, so downloads use `gh`
  (`sudo apt install gh`, or `brew install gh`), logged in once with
  `gh auth login`. On a Mac use a terminal on its own desktop: over SSH, `gh`
  cannot read its login.
- **Options** go after `sh -s --`: `--no-voice`, `--no-hooks`, `--no-gnome`,
  `--model base.en`, `--version 0.2.0`.
- **Ulanzi Studio** and vibekey want the same receiver: quit Studio first.
- **Codex** runs new hooks only once you trust them: after setup, type
  `/hooks` in Codex and trust the vibekey entries (once).

**Linux** asks for your password once, for the package. After the first
install on GNOME, log out and back in to start the extension.

**macOS** asks for two permissions, both for Vibekey:

- **Accessibility**, called **Device Control and Data Access** in macOS 27
  (System Settings > Privacy & Security): key actions and typed dictation, and
  on macOS 26 also keeping wake presses off the desktop. The installer waits
  for it, and vibekeyd restarts by itself once it is allowed.
- **Microphone**, at the first dictation.

The app is signed with a certificate made on your Mac, so the permissions
survive updates. Studio can stay installed, but not running: if it is open when
vibekey starts, vibekey asks you to quit it and carries on once it has closed.

### The .deb by itself

Download `vibekey_<version>_amd64.deb` from the releases, then:

    sudo apt install ./vibekey_*.deb
    vibekey setup          # voice input, agent hooks (Claude Code, Codex, pi), GNOME extension, checks

The daemon runs right after the first command; the second is optional and takes
the same options as above.

### Updates

vibekey looks for a new release once a day and asks: Install, Later (tomorrow)
or Skip this version. Nothing is installed unless you choose Install; on Linux
it then asks for your password. By hand: `vibekey update`. To turn the check
off, set `check = false` under `[updates]` in the config.

### From source, and removal

    ./install.sh --build         # in a checkout; needs Rust, git, cmake, a C++ compiler

    vibekey hooks uninstall      # first, on both systems
    vibekey hooks uninstall codex
    vibekey hooks uninstall pi
    sudo apt purge vibekey       # Linux
    launchctl bootout gui/$(id -u)/io.github.jacob-huang.vibekey            # macOS
    launchctl bootout gui/$(id -u)/io.github.jacob-huang.vibekey-whisper
    rm -r ~/Applications/Vibekey.app ~/.local/bin/vibekey ~/Library/LaunchAgents/io.github.jacob-huang.vibekey*

Speech models stay in `~/.local/share/vibekey`, settings in `~/.config/vibekey`.

## Everyday use

Everyday commands: `vibekey status`, `vibekey check`, `vibekey monitor` (live events),
`vibekey sessions`, `vibekey keys`, `vibekey device`, `vibekey voice deliver [type|orca]`.
If the keypad's lights stay dark while it works otherwise, run
`vibekey fix-lights` before turning it off and on.

### Keypad settings

`vibekey device` shows the settings stored on the keypad itself;
`vibekey device set <setting> <value>` changes one and reads it back:

| Setting | Values | On our unit |
| --- | --- | --- |
| `noise-reduction` | `on`, `off` (on cuts room noise about 16 dB) | off |
| `standby` | 10 s to 1 h, e.g. `300`, `5m` | 5 min |
| `sleep` | `never`, or 1 min to 24 h, e.g. `1h` (asleep: offline until a key press) | 1 h |
| `lights` | `active` (agent states), `on` (all solid), `off` | active |
| `brightness` | 0 to 20, every LED | 7 |

They live on the keypad, so they go with it to other computers and stay
after vibekey stops. Standby and sleep only start once vibekey has handed
the keys back to the firmware (after 5 idle minutes).

## Documentation

- [docs/CONFIG.md](docs/CONFIG.md): bindings, gestures, macros, LED patterns, hook mapping, Orca, timings
- [docs/LIGHTS.md](docs/LIGHTS.md): every agent state, what it looks like and what sets it
- [docs/VOICE.md](docs/VOICE.md): dictation, delivery choices, speech models measured
- [docs/PROTOCOL.md](docs/PROTOCOL.md): the vendor protocol, with the evidence for each claim
- [docs/PLAN.md](docs/PLAN.md): design and phased plan, with status
- [docs/COMPARISON.md](docs/COMPARISON.md): vibekey next to HaloKey and the other AU05 projects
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
| `install.sh` | The one-line installer |
| `packaging/` | `.deb` and `Vibekey.app` builds, the speech-to-text server build, services, `vibekey setup` and `vibekey check` |

## Socket protocol

`$XDG_RUNTIME_DIR/vibekey/vibekeyd.sock` (macOS:
`~/Library/Application Support/vibekey/vibekeyd.sock`), one JSON object per line.
Requests: `{"cmd":"ping"}`, `{"cmd":"status"}`, `{"cmd":"subscribe"}`,
`{"cmd":"sessions"}`, `{"cmd":"orca.show","handle":"…"}` (a listed session's Orca terminal to the front),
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
