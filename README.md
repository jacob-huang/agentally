# vibekey: open driver for the Ulanzi AU05 Vibe Key

Unaffiliated with Ulanzi. Linux first; macOS planned. See the
[plan](Ulanzi%20AU05%20Vibe%20Key%20open%20driver%20plan%20and%20design%20for%20Linux%20and%20macOS.md),
[protocol notes](docs/PROTOCOL.md) and [Phase 0 report](docs/phase0-report.md).

## Layout

| Path | What |
| --- | --- |
| `crates/vibekey-proto` | Vendor-channel codec: TEA, frames, key table, lighting, status (from HaloKey) |
| `crates/vibekey-hid` | hidapi transport for the vendor channel and the standard interface (from HaloKey) |
| `crates/vibekey-api` | JSON-lines socket protocol shared by daemon and clients |
| `crates/vibekeyd` | Daemon: owns the receiver, vendor mode, idle handoff, socket server |
| `crates/vibekey` | CLI client: `ping`, `status`, `monitor` |
| `tools/` | Python capture and test tools used in Phase 0 |
| `fixtures/` | Decrypted captures from our unit, replayed by the tests |
| `packaging/linux/` | udev rule, systemd user unit, install script |

## Install (Linux)

    sudo -A install -m 0644 packaging/linux/70-vibekey.rules /etc/udev/rules.d/
    sudo -A udevadm control --reload-rules && sudo -A udevadm trigger --subsystem-match=hidraw
    packaging/linux/install.sh
    vibekey status
    vibekey monitor

## Behaviour

- While `vibekeyd` runs, the unit is in **vendor mode**: the keys and knob type
  nothing and arrive as events on the socket.
- After 5 minutes without input (`--idle-handoff`, 0 = never) the daemon hands
  the keys back to the firmware so the key unit can go to standby. The next
  touch resumes vendor mode, but that first press also types whatever the
  on-device key table holds (Super+E on the top key with the current table).
- Stopping the daemon (SIGTERM, `systemctl --user stop vibekeyd`) hands the
  keys back immediately.

## Socket protocol

`$XDG_RUNTIME_DIR/vibekey/vibekeyd.sock`, one JSON object per line.
Requests: `{"cmd":"ping"}`, `{"cmd":"status"}`, `{"cmd":"subscribe"}`.
Events after `subscribe` (preceded by the current device and battery state):

    {"type":"event","t_ms":…,"event":{"kind":"button","button":"key1","pressed":true}}
    {"type":"event","t_ms":…,"event":{"kind":"knob","delta":-1}}
    {"type":"event","t_ms":…,"event":{"kind":"battery","battery":{"millivolts":4105,"percent":100,"charging":true}}}
    {"type":"event","t_ms":…,"event":{"kind":"device","connected":true,"key_unit_online":true,"mode":"vendor"}}

Buttons: `key1` (top), `key2` (middle), `key3` (bottom), `knob` (press).
