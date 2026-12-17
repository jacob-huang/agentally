# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

Agentally (called vibekey before 0.3.0; the old names survive as compat links)
drives the Ulanzi Vibekey AU05 keypad on Linux and macOS: a daemon `agentallyd` owns
the USB receiver, turns key and knob gestures into actions, lights the keys
from coding agents' states, and serves a local socket to the CLI and the
desktop indicators. The repository is public (`jacob-huang/agentally`).

## Commands

CI (`.github/workflows/ci.yml`) runs exactly this; run all of it before a
commit:

```sh
cargo fmt --all --check
cargo test --workspace --locked          # includes replaying every capture in fixtures/
cargo clippy --workspace --all-targets --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
for f in install.sh packaging/*.sh packaging/*/*.sh; do sh -n "$f"; done
python3 -m unittest discover -s examples/waybar -v
! grep -rnE 'sudo +[-]A' install.sh README.md docs packaging .github   # see below
```

- One crate or one test: `cargo test -p agentally config_summary`,
  `cargo test -p agentallyd -- engine::tests::name --exact`.
- macOS-only code (`#[cfg(target_os = "macos")]`: AppKit menu bar,
  CGEvent keys, AudioQueue, focus) does not build on Linux. CI has a macOS
  job; locally, check it on a Mac (below).
- Packages: `packaging/debian/build-deb.sh` → `target/debian/agentally_<v>_amd64.deb`;
  `packaging/macos/build-app.sh` → `target/macos/Agentally.app` (its
  `Contents/Resources/install-app.sh` signs and installs it). Both build
  whisper.cpp via `packaging/build-whisper.sh`, cached under `build/`.
- From source onto this machine: `./install.sh --build`.
- The GNOME extension (`packaging/gnome-shell/agentally@agentally/`) is
  plain GJS, not built by cargo; `node --check` catches syntax errors.
  GJS keeps a module by its URL until logout, so `extension.js` is a
  loader that imports the rest under a new `?v=` path whenever the files
  change (each version registers its own GType name). Changes to the
  loader itself still need a log out and back in.

## Architecture

Workspace crates, from the wire up:

- `agentally-proto`: the vendor protocol as pure logic (TEA-encrypted 64-byte
  frames on report `0x55`, key table, lighting, status, events). No I/O.
  Evidence for each field is in `docs/PROTOCOL.md`.
- `agentally-hid`: blocking hidapi transport for the vendor interface,
  used from one device thread only.
- `agentally-api`: the JSON-lines Unix-socket protocol (`Request`,
  `Message`, `Status`, `Event`) shared by daemon and clients, documented for
  outsiders in `docs/API.md`. `API_VERSION` changes only additively within a
  version (new fields get `#[serde(default)]`; clients skip unknown events).
  Also `agents.rs`: the coding agents the menus can open and how each takes
  a first message.
- `agentally-config`: `default.toml` (the commented reference, embedded)
  overlaid line by line with the user's `~/.config/agentally/config.toml`,
  validated into `Config`. Unknown fields are errors.
- `agentallyd`: one device thread (`device.rs`) runs the active driver; `au05.rs`
  owns the receiver and runs `engine.rs`, the device policy with no I/O (heartbeat every 0.8 s = vendor
  mode, idle handoff back to the firmware's own key table, light writes as
  diffs, restoring the user's original lights on exit). `hub.rs` is the
  state shared with the socket server (`server.rs`) and subscribers.
  `sessions.rs` reduces agent sessions to the most urgent state, which
  `lights.rs` maps to patterns. `grab.rs` holds the receiver's standard
  input devices exclusively so firmware-typed keys never reach the desktop;
  the kernel drops the grab when the process exits, so the keypad falls back
  to its own keys whenever agentallyd is not running. The config file is
  reloaded on change; an invalid file keeps the previous config and is
  reported (`config` event).
- Devices: the catalog of what agentally can drive (`au05`, `siri_remote`:
  controls, lights, battery) is `agentally_api::devices`. In `agentallyd`
  the device boundary is `driver.rs` (the `Driver` trait; `has_driver`,
  `driver_for`); `au05.rs` is the AU05's driver (the receiver, heartbeat,
  lights, grab) and `device.rs` runs one driver at a time. `selection.rs`
  keeps the sticky choice (auto or a device) and the recent order in
  `$XDG_STATE_HOME/agentally/devices.json`. The Siri Remote's drivers are
  `siri_remote_linux.rs` (BlueZ D-Bus) and `siri_remote_macos.rs` (hidapi,
  `hidutil` key mapping), sharing `siri_remote.rs`. Per-device layouts are
  `[devices.<id>.*]` in the config; the legacy AU05 tables mean
  `[devices.au05.*]`.
- `agentally`: the CLI. Agents' hooks call `agentally hook <agent> <event>`
  (`hooks.rs` installs them into each agent's settings; pi and opencode get
  plugins), which becomes a session state in the daemon via the
  `[hooks.<agent>]` config tables. Also setup, update, stop/start
  (`lifecycle.rs`), and `config guide|summary|agent|check|…`.
- `agentally-menubar`: `agentally-menubar` (macOS, AppKit, `mac.rs`) and
  `agentally-tray` (Linux desktops other than GNOME, StatusNotifierItem,
  `tray.rs`). Both render from `view.rs`, which is pure and unit-tested.
  GNOME uses the extension instead; the three menus are kept in step by
  hand.

Process lifecycle: Linux uses systemd user units (`agentallyd.service`;
`agentally-whisper.service` is `PartOf` it) plus XDG autostart for the
tray; macOS uses launchd agents `io.github.jacob-huang.agentally{,-menubar,-whisper}`.
Speech-to-text is a local whisper.cpp HTTP server on `127.0.0.1:8178`.

## Conventions and gotchas

- Docs that the code checks: `crates/agentally/src/config_guide.md` is
  printed by `agentally config guide` for coding agents; its TOML recipes
  are parsed in tests, and the user-facing prompt (`AGENT_PROMPT`) must
  appear verbatim in README.md, docs/CONFIG.md and packaging/setup.sh.
  Change one, change all.
- No `sudo -A` in anything shipped: `-A` needs this machine's password
  helper. Shipped scripts say `sudo`.
- Configuring agentally is meant to happen by asking a coding agent
  (`agentally config agent`, "Configure with …" in the menus); `config
  edit` exists but the menus no longer offer it.
- Every user-visible change gets a line under `## Unreleased` in
  CHANGELOG.md. A release renames that heading to `## <version>`, bumps
  `version` in the workspace `Cargo.toml` (and `Cargo.lock`), and pushes a
  `v<version>` tag; `release.yml` builds the .deb (on Ubuntu 22.04 for the
  oldest libc) and the macOS tarball and publishes them.
- `fixtures/` holds decrypted captures from a real unit that tests replay;
  `refs/` (third-party projects) and `build/` are git-ignored.
- `docs/PUBLISHING.md` records what may be published (the TEA key is
  published deliberately; screenshots show made-up agents only).

## Testing beyond unit tests

- A Mac over SSH (`PATH` needs `~/.local/bin`; cargo at
  `~/.cargo/bin/cargo`). Sync with
  `rsync -az --exclude target --exclude build --exclude .git --exclude refs ./ <mac>:<dir>/`
  and run clippy/tests there.
- Tray on other desktops: `tools/vm/` (QEMU machines for KDE Plasma,
  Cinnamon, XFCE, Sway, Hyprland; see its README). They share SSH port
  2222, so power one off completely before starting the next. Over SSH,
  `pkill -f` patterns must not match the SSH command itself (use
  `"[s]leep 600"`).
- GNOME top bar without touching the real session: a headless
  `gnome-shell --headless --virtual-monitor` under `dbus-run-session` with
  `XDG_DATA_HOME` pointing at a copy of the extension.
  `tools/gnome-screenshot.sh [dictation|agent|none]` does this to retake
  the README's `docs/screenshots/linux-gnome.png` with made-up agents and
  status; its `Shell.Eval` calls are a model for other checks.
