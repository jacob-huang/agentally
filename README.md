# vibekey: open driver for the Ulanzi AU05 Vibe Key

Unaffiliated with Ulanzi. Linux first; macOS planned. See the
[plan](Ulanzi%20AU05%20Vibe%20Key%20open%20driver%20plan%20and%20design%20for%20Linux%20and%20macOS.md),
[protocol notes](docs/PROTOCOL.md), [configuration](docs/CONFIG.md), [LED states](docs/LIGHTS.md), [voice input](docs/VOICE.md) and [Phase 0 report](docs/phase0-report.md).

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

## Layout

| Path | What |
| --- | --- |
| `crates/vibekey-proto` | Vendor-channel codec: TEA, frames, key table, lighting, status (from HaloKey) |
| `crates/vibekey-hid` | hidapi transport for the vendor channel and the standard interface (from HaloKey) |
| `crates/vibekey-api` | JSON-lines socket protocol shared by daemon and clients |
| `crates/vibekey-config` | Config file: built-in defaults (`default.toml`), parsing and validation |
| `crates/vibekeyd` | Daemon: owns the receiver, vendor mode, idle handoff, gestures, key actions, voice input, agent sessions, LEDs, socket server |
| `crates/vibekey` | CLI client: `ping`, `status`, `monitor`, `session`, `sessions`, `hook`, `hooks`, `config` |
| `tools/` | Python capture and test tools used in Phase 0 |
| `fixtures/` | Decrypted captures from our unit, replayed by the tests |
| `packaging/linux/` | udev rule, systemd user units, install scripts (daemon, local whisper.cpp server) |

## Install (Linux)

    sudo -A install -m 0644 packaging/linux/70-vibekey.rules /etc/udev/rules.d/
    sudo -A udevadm control --reload-rules && sudo -A udevadm trigger --subsystem-match=hidraw
    packaging/linux/install.sh
    vibekey status
    vibekey monitor
    vibekey hooks install    # Claude Code hooks → LEDs; `vibekey hooks uninstall` removes them
    vibekey config init      # optional: write the commented defaults to ~/.config/vibekey/config.toml
    packaging/linux/whisper-setup.sh   # local speech-to-text for voice input (needs git, cmake, g++)

The udev rule covers both the receiver and `/dev/uinput` (needed for key
actions).

## Behaviour

- While `vibekeyd` runs, the unit is in **vendor mode**: keys and knob do what
  the config binds them to (defaults: top key voice input, middle key Enter,
  bottom key Escape, knob Up/Down; see [docs/CONFIG.md](docs/CONFIG.md)) and
  every gesture is published on the socket.
- **Voice input:** hold the top key and speak, or double-tap it for
  hands-free dictation; the transcript is typed at the cursor without
  pressing Return ([docs/VOICE.md](docs/VOICE.md)).
- After 5 minutes without input and with no active agent session
  (`--idle-handoff`, 0 = never) the daemon hands the keys back to the firmware
  so the key unit can go to standby. The next
  touch resumes vendor mode. vibekeyd holds the unit's input devices, so
  that press is not typed from the on-device key table, and if the table
  names the control unambiguously the press counts as a gesture
  (`vibekey keys`, [docs/CONFIG.md](docs/CONFIG.md#bindings-here-not-on-the-device)).
- Stopping the daemon (SIGTERM, `systemctl --user stop vibekeyd`) hands the
  keys back immediately and restores your original LED settings.
- The LEDs show the most urgent agent state across sessions: see
  [docs/LIGHTS.md](docs/LIGHTS.md) for every state, what it looks like and
  what sets it.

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
