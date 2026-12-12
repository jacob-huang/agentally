# Phase 0 report

2026-12-08. Unit serial `202609081030`, receiver and key unit firmware 4.6.3,
Ubuntu 26.04, kernel 7.0, Rust 1.93.1.

## Exit criteria

| Criterion | Result |
| --- | --- |
| Merged `PROTOCOL.md` with every claim marked | Done: `docs/PROTOCOL.md` |
| Descriptor dumps | Done: `docs/descriptors/` |
| Decrypted fixture frames | Done: `fixtures/` (read-only query replies, native-mode sweep, vendor-mode sweep, mic gating key log) |
| Go or no-go on halokey | **Go, for `halokey-proto` and `halokey-hid` only** (below) |

## Host setup done

- `rustc`, `cargo`, `libudev-dev`, `pkg-config`, `evtest` from Ubuntu packages.
- `/etc/udev/rules.d/70-agentally.rules`: `uaccess` on the AU05 hidraw nodes, so
  no root is needed. The uinput rule from halokey was left out until Phase 3.
- `hid-tools` (`hid-recorder`) is not packaged for 26.04; `tools/au05cap.py`
  covers what Phase 0 needed.

## What changed relative to the plan

1. **No 4-second reconnect loop on fw 4.6.3.** One enumeration at plug-in, zero
   disconnects across ~40 minutes with nothing holding the nodes open. The
   daemon still holds both interfaces open, but "stays connected 24 h" in the
   Phase 1 exit is no longer a risk item.
2. **The "voice key report" is just slot binding `0x01`.** Any slot bound to
   `0x01` is dropped by the kernel and visible only on hidraw. On our unit
   Studio left slots 1, 3, 4 and 5 bound to `0x01`, slot 0 to Super+E, slot 2
   to Escape.
3. **Native mode cannot tell knob left from right** with the current table
   (all `0x01`, separable from key presses only by a 3-5 ms pulse length). This
   settles the plan's design question: the daemon runs in **vendor mode
   (heartbeat)**, where all six controls arrive as distinct `8b 10` events and
   if 2 goes silent. The F13-F18 neutral table becomes the *fallback* for when
   the daemon is not running, not the primary input path.
4. **Input grab is not needed in vendor mode.** With the heartbeat on, the
   firmware stops sending keyboard reports, so `EVIOCGRAB` / IOHIDManager seize
   drop out of Phases 3 and 5 (keep them only for the native-mode fallback).
5. **Knob: 1 vendor event per click** (halokey saw 2). Gesture code must not
   assume either; make steps-per-detent a config value.
6. **Mic is not gated.** It streams continuously, mono duplicated to stereo,
   48 kHz. The daemon decides when to record from key events. Default level is
   low (about -38 dBFS for normal speech at desk distance), so apply gain or raise
   the ALSA capture control before speech-to-text.
7. **Heartbeat alone switches modes.** The host-online command `01 01 10 00 03`
   was not needed for events; it is still the documented way to hand back
   control (`… 00`) before standby, which matters because the heartbeat keeps
   the unit awake and drains the battery.

## halokey decision

**Go** on reusing `halokey-proto` (TEA, frames, key table, lighting, power,
status parsers; no external dependencies) and `halokey-hid` (hidapi transport,
usage-page selection, request/reply matching):

- MIT licence; 21 unit tests pass; builds in 15 s with stock Ubuntu Rust.
- Every parser matched our unit's replies byte for byte (status, battery, key
  table, lighting, mic flag).
- Upstream is a single squashed commit (2026-11-18), its CLI and error strings
  are Chinese via a `halokey-i18n` crate, and the project is pre-alpha.

Recommendation: **vendor** the two crates into this repo's workspace (keep the
MIT notice), drop the `i18n` dependency in favour of plain English errors, and
add our `fixtures/` as regression tests. Do not adopt `halokey-runtime`,
`-input` or the Tauri app: `agentallyd` has a different shape (socket API,
session registry, LED policy) and is simpler to write fresh than to bend.

## Still open after Phase 0

- Work-mode status commands and colours (plan discovery steps 5 and 6, needs a
  Windows VM with Studio, or Studio on a Mac).
- Persistence of slot writes across a power cycle (no writes made yet).
- Battery notice bytes 4 and 6; key-unit version bytes 7 and 9.
- Whether the receiver keeps echoing heartbeats with the key unit powered off,
  and the reconnect behaviour in that state.
- Optional: the Flipper Zero + nRF24 on this machine could sniff the 2.4 GHz
  link if a question comes up that USB cannot answer (for example what the key
  unit sends while the receiver reports it offline). Not needed so far.

## Suggested next step

Phase 1, adjusted: a Rust workspace with the vendored crates and a
`agentallyd` that runs in vendor mode (heartbeat every 0.8 s, idle handoff with
online `00`), publishes `key` / `knob` / `battery` events on a JSON-lines Unix
socket, plus `agentally monitor` and a systemd user unit.
