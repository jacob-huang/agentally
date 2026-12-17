# More than one kind of device: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One active device at a time behind a driver boundary in agentallyd, with the AU05 moved behind it unchanged, per-device layouts, sticky device selection, and the API, CLI and menus to switch. The Siri Remote is recorded and its library trialled first.

**Architecture:**
- A device catalog in `agentally-api` names each device's controls and capabilities.
- Config layouts are per device, and legacy AU05 tables keep their meaning.
- `device.rs` becomes a device-neutral loop driving one `Driver`. The AU05 run loop moves unchanged into `au05.rs`.
- A pure `selection.rs` decides which device is active, from a state file.

**Tech Stack:** Rust workspace (serde, toml, hidapi), GJS for the GNOME extension, AppKit (macOS menu bar), StatusNotifierItem (tray).

**Spec:** `docs/superpowers/specs/2026-12-16-multi-device-design.md`

**Scope:** spec steps 1–3. Step 4 (the Siri Remote driver: evdev/IOHID or the BLE library) gets its own plan once Task 1's findings are back with the user, as the spec requires. Spec items that need a second working driver are listed under "Deferred to the step 4 plan" at the end.

## Global Constraints

- Before each commit run CI exactly:
  - `cargo fmt --all --check`
  - `cargo test --workspace --locked`
  - `cargo clippy --workspace --all-targets --locked -- -D warnings`
  - `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked`
  - the `sh -n` loop
  - the waybar unittest
  - the grep for sudo with the askpass flag
- macOS-only code is checked on the Mac: rsync as in CLAUDE.md, then clippy and tests there.
- API changes are additive within `API_VERSION` 1. New `Status` fields get `#[serde(default)]`. `Event::Button`, `Event::Knob` and `Event::Gesture` keep being emitted for the AU05.
- Config: unknown fields stay errors. Legacy `[bindings.*]`, `[lights.*]`, `[device]`, `voice.cancel` and `[profiles.<n>.bindings.*]` keep meaning the AU05, forever.
- Each AU05 table set both ways in the user's file (legacy and `[devices.au05…]`) is an error naming both places.
- No visible change for an AU05-only user: menu text, CLI output, lights and setup prompts stay the same.
- Every user-visible change gets a line under `## Unreleased` in CHANGELOG.md.
- `AGENT_PROMPT` stays verbatim in README.md, docs/CONFIG.md and packaging/setup.sh. The `config_guide.md` recipes must still parse.
- No sudo with the askpass flag in anything shipped (CI greps docs/ too).
- Device ids: `au05`, `siri_remote`. Display names: "Ulanzi AU05", "Siri Remote". Menu short names: "Keypad" (AU05), "Siri Remote".
- Remembered state lives in `$XDG_STATE_HOME/agentally/devices.json` (default `~/.local/state`), next to `original-lights.json`. Switching never writes config.toml.

## Review Focus

1. **An existing user config** with `[bindings.key3]`, `voice.cancel` and a `[profiles.browser.bindings.knob]` loads to exactly the same bindings as before. Test in Task 3.
2. **A corrupt or unreadable `devices.json`** falls back to the upgrade default (AU05 set up and most recent) with a log line, and never crashes or picks nothing. Test in Task 6.
3. **Switching while recording or holding a key:** dictation is discarded and held keys released before the old driver lets go. Nothing is left typing or recording. Test in Task 4 (`reset` returns releases) plus a manual check in Task 7.
4. **A new client talking to an older daemon:** `Status` JSON without `device` or `devices` parses, and the menus fall back to today's AU05 wording. Tests in Tasks 2 and 10.
5. **`agentally device use` with a typo, or with a device that has no driver yet:** a clear error listing the valid ids, and the active device unchanged. Test in Task 7.

---

### Task 1: Record the Siri Remote and try the BLE library (spec step 1)

**Files:**
- Create: `docs/devices/SIRI_REMOTE.md` (findings)
- Create: `fixtures/siri_remote/linux-evdev.txt`, `fixtures/siri_remote/macos-hid.txt`

**Interfaces:** Produces the confirmed control list (names, and whether each arrives as a key or as click plus position) that Task 2's `SIRI_REMOTE` uses.

- [ ] Ask the user to pair the A2540 with this Linux machine (hold TV and Volume Up). Find its evdev nodes in `/proc/bus/input/devices` and note the Bluetooth vendor:product.
- [ ] Record each control with `evtest` into the fixture: select, ring up/down/left/right, back, tv, play_pause, siri, volume up/down, mute, power. Note any that never arrive, and whether the ring arrives as keys or as a click with ABS position.
- [ ] Check the grab: while `evtest --grab` holds the nodes, a press must not reach the focused window.
- [ ] Let the remote sleep, press a key, and note whether the first press reaches the desktop. Repeat 10 times and record the count.
- [ ] On the Mac (via SSH plus the user pairing it there), record input reports with a short hidapi dump and confirm the seize.
- [ ] Clone https://github.com/The1TrueJoe/siri-remote into `refs/`, read it, and run its CLI against the A2540. Note:
  - buttons, ring, touchpad, battery and audio each: works or not;
  - whether the audio keeps up at the default connection interval;
  - its licence;
  - whether it conflicts with the kernel HID driver holding the same remote.
- [ ] Write `docs/devices/SIRI_REMOTE.md` with these results and a recommendation (evdev or the library on Linux). Commit, then report the findings to the user. The step 4 plan waits on their answer; Tasks 2–11 do not.

### Task 2: Device catalog and additive API types

**Files:**
- Create: `crates/agentally-api/src/devices.rs`
- Modify: `crates/agentally-api/src/lib.rs`, `docs/API.md`

**Interfaces:**
- Produces in `agentally_api::devices`:
  - `pub struct ControlSpec { pub name: &'static str, pub label: &'static str, pub turns: bool }`. The label is a phrase such as "the top key", "the knob", "Select".
  - `pub struct DeviceKind { pub id: &'static str, pub name: &'static str, pub short: &'static str, pub controls: &'static [ControlSpec], pub lights: bool, pub battery: bool, pub settings: bool }`
  - `pub const AU05: DeviceKind`, `pub const SIRI_REMOTE: DeviceKind`, `pub const ALL: &[&DeviceKind]` (AU05 first), `pub fn find(id: &str) -> Option<&'static DeviceKind>`
  - `impl DeviceKind { pub fn control(&self, name: &str) -> Option<&'static ControlSpec> }`
- Produces in `agentally_api`:
  - `pub struct DeviceInfo { pub id: String, pub name: String, pub short: String, pub controls: Vec<String>, pub lights: bool, pub battery: bool, pub settings: bool, pub automatic: bool }`
  - `pub struct KnownDevice { pub id: String, pub name: String, pub set_up: bool, pub present: bool, pub active: bool }`
  - `Status` gains `#[serde(default)] device: Option<DeviceInfo>` and `#[serde(default)] devices: Vec<KnownDevice>`.
  - `Request::UseDevice { device: String }`, where `"auto"` means automatic.
  - New events:
    - `Event::Control { device: String, control: String, pressed: bool }`
    - `Event::ControlTurn { device: String, control: String, delta: i32 }`
    - `Event::ControlGesture { device: String, control: String, gesture: Gesture }`
    - `Event::ActiveDevice { device: Option<String> }`

- [ ] Write the failing tests in `lib.rs` tests:
  - `au05_controls_are_the_four_buttons`: names `["key1","key2","key3","knob"]`, and only the knob turns.
  - `every_au05_control_parses_as_a_button`: `Button::parse(c.name).is_some()` for each.
  - `siri_remote_has_no_lights_and_no_turning_control`.
  - `find_knows_both_ids_and_nothing_else`: `find("au05")`, `find("siri_remote")`, and `find("auto") == None`.
  - `status_without_device_fields_parses`: an older daemon's Status JSON gives `device == None` and `devices` empty.
  - `use_device_round_trips`.
- [ ] Run `cargo test -p agentally-api`. Expected: FAIL (module missing).
- [ ] Implement as above. Use Task 1's control list for `SIRI_REMOTE`. AU05 labels are "the top key", "the middle key", "the bottom key" and "the knob", matching `presstest.rs`.
- [ ] Document the new fields, request and events in `docs/API.md`, including that old clients skip the new events.
- [ ] Run `cargo test -p agentally-api`. Expected: PASS. Run full CI. Commit: "api: device catalog, device status fields, use-device request, control events".

### Task 3: Per-device layouts in the config

**Files:**
- Modify: `crates/agentally-config/src/lib.rs`, `crates/agentally-config/default.toml`, `crates/agentally/src/config_summary.rs`, `crates/agentally/src/config_guide.md` (only if a recipe names controls)

**Interfaces:**
- Consumes: `agentally_api::devices::{find, ALL, DeviceKind}` (Task 2).
- Produces:
  - `pub struct Layout` with:
    - `pub fn action(&self, control: &str, gesture: Gesture) -> &Action`
    - `pub fn is_bound(&self, control: &str, gesture: Gesture) -> bool`
    - `pub fn voice_starts_on(&self, control: &str) -> bool`
    - `pub fn voice_cancel(&self) -> Option<&'static str>`
    - `pub fn bindings(&self) -> Vec<(&'static str, Gesture, &Action)>`
  - `Config::layout(&self, device: &str) -> &Layout`. An unknown id gets an empty layout.
  - `Config::with_profile` overlays per device.
  - `Profile` stores layouts per device.
  - `Voice.cancel` moves to `Layout`.
  - `Config::action`, `is_bound` and `voice_starts_on` taking `Button` are removed. Callers use `layout("au05")`.
- Config text:
  - `[devices.<id>.bindings.<control>]`, `devices.<id>.voice_cancel`, `[devices.<id>.lights.<state>]` (au05 only);
  - `[profiles.<n>.devices.<id>.bindings.<control>]`.
- Before merging, `fn canonicalize_au05(user: &mut Table) -> Result<(), String>` moves the user's `devices.au05.*` into the legacy places. Errors:
  - `"devices.au05.bindings and bindings both set; keep one"`;
  - likewise for `lights`, `voice_cancel`/`voice.cancel` and each profile.
- `merge` treats `devices.<id>.bindings.<control>.<gesture>` (path length 4) and `profiles.<n>.devices.<id>.bindings.<control>.<gesture>` (path length 6) as whole leaves.
- Validation messages:
  - `devices.<x>: unknown device (au05, siri_remote)`;
  - `devices.siri_remote.bindings.<c>: unknown control (<list>)`;
  - `…: <c> does not turn` (AU05 keeps `only the knob turns`);
  - `devices.siri_remote.lights: the Siri Remote has no lights`.
- `default.toml` gains `[devices.siri_remote.bindings.*]`, the spec's default layout table, with comments.

- [ ] Write the failing tests:
  - `legacy_au05_tables_mean_the_same_as_before`: a user file with `[bindings.key3] tap = "Ctrl+C"`, `voice.cancel = "key3"` and `[profiles.browser.bindings.knob] left = "Ctrl+Shift+Tab"` gives those on `layout("au05")` and on the profile overlay.
  - `devices_au05_equals_legacy`: `[devices.au05.bindings.key3] tap = "Ctrl+C"` gives the same layout as the legacy form.
  - `au05_both_ways_is_an_error_naming_both`.
  - `siri_defaults_load`: `layout("siri_remote").action("back", Tap)` is Escape; `hold` on `siri` is Voice.
  - `siri_bindings_do_not_touch_au05`: setting `select` leaves `layout("au05")` equal to the built-in.
  - `unknown_device_control_and_turn_errors`, `siri_lights_is_an_error`.
  - `profile_device_bindings_overlay_only_that_device`.
  - `siri_binding_value_replaces_whole`: `{ command = … }` doesn't mix with a default `{ hold = … }`.
- [ ] Run `cargo test -p agentally-config`. Expected: FAIL.
- [ ] Implement. Then update `config_summary.rs`: it shows one device's layout, using `ControlSpec.label` capitalised, and `config summary --device <id>` picks one (default: the active device from status, else au05). AU05 output stays byte-identical; the existing summary tests must pass unchanged.
- [ ] Run `cargo test --workspace`. Expected: PASS, with existing config tests unchanged. CI. Commit: "config: per-device layouts under [devices.<id>]; legacy tables stay the AU05's".

### Task 4: Gestures and controls on control names

**Files:**
- Modify: `crates/agentallyd/src/gesture.rs`, `crates/agentallyd/src/device.rs` (`Controls`), `crates/agentallyd/src/voice.rs` (cancel lookup)
- Create: `crates/agentallyd/src/driver.rs` (just the `Input` type for now)

**Interfaces:**
- Consumes: `Layout` (Task 3), `DeviceKind` (Task 2).
- Produces:
  - `pub enum Input { Press(&'static str), Release(&'static str), Turn(&'static str, i32), Lost }`, where `Lost` means held keys' releases won't come.
  - `Recognizer` keyed by `&'static str`:
    - `button(control, pressed, now, bound) -> Vec<(&'static str, Gesture)>`
    - `turn(control, delta, now) -> Vec<…>` replaces `knob`
    - `tick`, `swallow` and `reset` return the same pair type.
  - `Controls::on_input(&mut self, hub: &Hub, device: &'static DeviceKind, input: Input, now: Instant)` replaces `on_event`.
  - `Controls` keeps `device: &'static DeviceKind` and looks up `cfg.layout(device.id)`.
  - Gestures publish `Event::ControlGesture` always, plus `Event::Gesture` when `Button::parse(control)` is some and the device is au05.
  - Inputs publish `Event::Control` and `Event::ControlTurn` likewise, alongside `Event::Button` and `Event::Knob` for the AU05.
  - `ack_on_any_key` moves into `on_input` on `Press`.

- [ ] Write the failing tests in `gesture.rs`:
  - Port every existing test to string controls.
  - `turn_gestures_follow_the_named_control`: `turn("knob", 1)` gives `("knob", Right)`, and a press-turn gives `PressRight`.
  - `reset_releases_held_controls_by_name`: after `button("siri", true)` and a hold, `reset()` contains `("siri", Release)`.
- [ ] Run `cargo test -p agentallyd gesture`. Expected: FAIL to compile.
- [ ] Implement. `execute()` maps the engine's `Emit(Event::Button)` and `Emit(Event::Knob)` to `Input::Press`/`Release`/`Turn("knob", d)` for `controls.on_input`. The AU05 events are still published, but only once (not again in `on_input`).
- [ ] Run `cargo test --workspace`. Expected: PASS, including `tests/fixtures.rs` replays unchanged. CI. Commit: "agentallyd: gestures and bindings by control name, ready for other devices".

### Task 5: Driver boundary, with the AU05 moved behind it (spec step 2)

**Files:**
- Modify: `crates/agentallyd/src/driver.rs`, `crates/agentallyd/src/device.rs`, `crates/agentallyd/src/lib.rs`
- Create: `crates/agentallyd/src/au05.rs`

**Interfaces:**
- Produces in `driver.rs`:
  ```rust
  pub trait Driver {
      fn kind(&self) -> &'static DeviceKind;
      /// Whether the device is attached, without opening it.
      fn present(&mut self) -> bool;
      /// Open if attached. Ok(false) while absent (caller waits RETRY).
      fn open(&mut self, hub: &Hub) -> Result<bool, String>;
      fn is_open(&self) -> bool;
      /// Service the device for up to POLL; inputs in arrival order.
      /// Err: it went away (the driver is closed again).
      fn poll(&mut self, hub: &Hub, now: Instant, out: &mut Vec<Input>) -> Result<(), String>;
      fn configure(&mut self, cfg: &agentally_config::Config, settings: &Settings);
      /// Show the most urgent agent state; no-op without lights.
      fn show(&mut self, cfg: &agentally_config::Config, agent: AgentState);
      /// Fill connected, battery and the device's own Status fields.
      fn fill_status(&self, s: &mut Status);
      /// Give the device back as found (AU05: restore lights, hand back).
      fn release(&mut self, hub: &Hub);
  }
  pub fn driver_for(id: &str) -> Option<Box<dyn Driver>>; // au05 only in this plan
  ```
- `au05.rs`: `pub struct Au05` owns everything the current `run` loop holds per connection:
  - `HidApi`, `Transport`, `InputWatch` and `Grab`;
  - `Engine`, `repair`, `dev_job`, `keys_refresh`;
  - the macOS Studio guard.
  It runs that code inside `open`, `poll`, `show` and `release`. The engine's mode change to `Native` yields `Input::Lost`. `drive_lights` and `set_pattern`/`steady`/`brightness`/`speed` move into `show`.
- `device.rs::run` becomes the neutral loop. Per iteration:
  1. poll the driver;
  2. pass inputs to `controls.on_input`;
  3. config reload (`configure`);
  4. `controls.tick`;
  5. sessions and the `Agent` event;
  6. `driver.show`;
  7. status every 500 ms (neutral fields plus `fill_status`).
  On stop: `controls.reset`, then `driver.release`.

- [ ] Before moving anything, note the outputs of `agentally status --json` and `agentally keys` on the unit for comparison.
- [ ] Move the code. Keep every log line and error text. `publish_status` splits into neutral fields and `Au05::fill_status`.
- [ ] Run `cargo test --workspace`. Expected: PASS, with fixture replays unchanged. CI on Linux and on the Mac.
- [ ] Manual check on the AU05 (Linux, then the Mac). Each must match before the move:
  - press test;
  - knob paging;
  - hold to dictate;
  - lights follow a Claude Code session;
  - idle handoff after `idle_handoff_s` and a wake press kept off the desktop;
  - `agentally device` settings read;
  - `agentally fix-lights` dry step;
  - lights restored on `agentally stop`;
  - `status --json` diff showing only the timing fields.
- [ ] Commit: "agentallyd: a driver boundary; the AU05 is its first driver (no change in behaviour)".

### Task 6: Remembered state and choosing the active device

**Files:**
- Create: `crates/agentallyd/src/selection.rs`
- Modify: `crates/agentallyd/src/device.rs` (move `original_path`'s base directory into `pub fn state_dir() -> Option<PathBuf>`)

**Interfaces:**
- Produces:
  - `#[derive(Serialize, Deserialize)] pub struct Remembered { pub choice: Choice, pub set_up: Vec<String>, pub recent: Vec<String> }`. `recent` is most recently active first.
  - `pub enum Choice { Auto, Device(String) }`, serialised as `"auto"` or the id.
  - `Remembered::load(path) -> Remembered`. A missing, corrupt or unreadable file gives `upgrade_default()` and a log line on corruption.
  - `upgrade_default()` is `{ Auto, set_up: ["au05"], recent: ["au05"] }`.
  - `Remembered::save(&self, path) -> Result<(), String>`, written atomically (temp file plus rename).
  - `Remembered::activated(&mut self, id)` moves the id to the front of `recent`.
  - `pub fn at_start(r: &Remembered, present: &dyn Fn(&str) -> bool, has_driver: &dyn Fn(&str) -> bool) -> Option<&'static DeviceKind>`. Rules:
    1. `Device(id)` gives that id, if it has a driver.
    2. `Auto`:
       - the first of `recent` if it is present;
       - else the first present set-up device in `recent` order, then catalog order;
       - else the first of `recent` (to wait for it);
       - else `None`.
       Only set-up devices with a driver are ever chosen.

- [ ] Write the failing tests:
  - `missing_file_means_au05_set_up_and_most_recent`
  - `corrupt_file_means_the_upgrade_default`
  - `explicit_choice_is_waited_for_when_absent`
  - `auto_keeps_the_last_active_when_present`
  - `auto_falls_back_to_a_present_set_up_device_at_start`
  - `auto_waits_for_the_last_active_when_nothing_set_up_is_present`
  - `not_set_up_is_never_chosen`
  - `no_driver_is_never_chosen`
  - `activated_moves_to_front_without_duplicates`
  - `save_then_load_round_trips`
- [ ] Run `cargo test -p agentallyd selection`. Expected: FAIL.
- [ ] Implement.
- [ ] Run the tests. Expected: PASS. CI. Commit: "agentallyd: remember the device choice; choose the active device at start (sticky)".

### Task 7: Switching devices in the daemon

**Files:**
- Modify: `crates/agentallyd/src/device.rs`, `crates/agentallyd/src/hub.rs`, `crates/agentallyd/src/server.rs`

**Interfaces:**
- Consumes: `selection` (Task 6), `driver_for` (Task 5), `Request::UseDevice` and `Event::ActiveDevice` (Task 2).
- Produces:
  - `Hub.use_device: Mutex<Option<(String, Sender<Result<(), String>>)>>`, the same pattern as `device_settings`.
  - The server answers `Message::Ok` or `Message::Error { message }`.
  - `pub fn check_use(id: &str, r: &Remembered, has_driver: &dyn Fn(&str) -> bool) -> Result<Choice, String>` in `selection.rs`. Errors:
    - `unknown device "x" (auto, au05, siri_remote)`;
    - `the Siri Remote is not supported yet`;
    - `the Siri Remote is not set up yet; run agentally setup`.
- The neutral loop at start picks with `at_start`, and publishes `Status.device` and `devices`. Presence comes from each driver's `present()`.
- On a `UseDevice` request (the only switch at run time, so it's sticky):
  1. `controls.reset`;
  2. `driver.release`;
  3. new driver;
  4. `activated`, `choice` set, saved;
  5. `Event::ActiveDevice`;
  6. status.
- `Status.connected` and `battery` come from the active driver.

- [ ] Write the failing tests in `selection.rs`:
  - `use_rejects_unknown_ids_listing_the_valid_ones`
  - `use_rejects_a_device_without_a_driver`
  - `use_rejects_a_device_not_set_up`
  - `use_auto_and_use_au05_are_accepted`
- [ ] Run the tests. Expected: FAIL.
- [ ] Implement the check, the request plumbing and the switch.
- [ ] Run `cargo test --workspace`. Expected: PASS. CI.
- [ ] Manual check on the AU05:
  - `agentally device use au05` and `use auto` answer OK, and the keys keep working;
  - while holding the voice key, `use au05` discards the recording and nothing is typed;
  - `use siri_remote` and `use sirri` give the errors above, and the active device is unchanged;
  - a restart keeps the choice from `devices.json`.
- [ ] Commit: "agentallyd: switch the active device on request; status names it".

### Task 8: `voice.source = "auto"` follows the active device

**Files:**
- Modify: `crates/agentallyd/src/voice.rs`, `crates/agentallyd/src/audioqueue.rs`, `crates/agentally-config/default.toml` (comment), `docs/VOICE.md`

**Interfaces:**
- Produces:
  - `pub enum Target { Named(String), Au05, Default }` and `pub fn capture_target(source: Option<&str>, device: &str) -> Target`.
  - `Voice::set_device(&self, id: &'static str)`, called by the neutral loop on every switch.
  - On Linux, `Default` runs `pw-record` without `--target`.
  - On macOS, `Capture::start(source: Option<&str>)`, where `None` means the default input device.

- [ ] Write the failing tests:
  - `auto_on_the_au05_finds_its_microphone` gives `Au05`.
  - `auto_on_another_device_uses_the_default_input` gives `Default`.
  - `an_explicit_source_wins_on_any_device` gives `Named`.
- [ ] Run `cargo test -p agentallyd voice`. Expected: FAIL.
- [ ] Implement. The AU05 error text stays the same.
- [ ] Run the tests. Expected: PASS. CI on Linux and the Mac. Commit: "voice: auto source follows the active device".

### Task 9: CLI: device list, device use, status, check, press test

**Files:**
- Modify: `crates/agentally/src/main.rs`, `crates/agentally/src/device.rs`, `crates/agentally/src/presstest.rs`, the status and check code

**Interfaces:**
- Consumes: `Status.device`, `Status.devices`, `Request::UseDevice`, `Event::Control`.
- Produces:
  - `DeviceAction::List` and `DeviceAction::Use { device: String }`.
  - `pub fn device_list_lines(s: &Status) -> Vec<String>`, one line per known device: name, "set up" or "not set up", "connected" or "not connected", and "← active (automatic)" or "← active (chosen)".
  - `agentally device` and `device set` on a device with `settings == false` print `The <name> has no settings stored on it.` and exit 1.
  - `agentally status` gains a `device:` line, e.g. `device: Ulanzi AU05 (automatic)`.
  - `check` runs AU05-only checks only when the AU05 is active.
  - The press test waits for `Event::Control` from the active device and names it by `ControlSpec.label`. AU05 wording is unchanged.

- [ ] Write the failing tests:
  - `device_list_marks_the_active_one_and_how_it_was_chosen`
  - `device_list_from_an_old_daemon_is_just_the_au05` (empty `devices`)
  - `press_test_names_controls_by_label`
- [ ] Run `cargo test -p agentally`. Expected: FAIL.
- [ ] Implement.
- [ ] Run the tests. Expected: PASS. CI. Manual: `agentally device list`, `device use auto`, `setup` press test on the AU05 unchanged. Commit: "cli: agentally device list/use; status names the device".

### Task 10: Menus: device header and Device submenu (all three)

**Files:**
- Modify: `crates/agentally-menubar/src/view.rs`, `crates/agentally-menubar/src/tray.rs`, `crates/agentally-menubar/src/mac.rs`, `packaging/gnome-shell/agentally@agentally/indicator.js`

**Interfaces:**
- Produces:
  - The view header uses `status.device.short` (`Keypad` when `device` is None, as from an older daemon). The texts are `"<short>: battery 80%"`, `"<short>: not connected"`, and `"Keypad: receiver not connected"` kept for the AU05.
  - `View.devices: Option<DeviceMenu>`, with `pub struct DeviceMenu { pub automatic: bool, pub items: Vec<DeviceItem> }` and `pub struct DeviceItem { pub id: String, pub label: String, pub active: bool, pub present: bool }`.
  - The submenu is shown only when a device other than the active one is set up. Its items are "Automatic" first, then set-up devices; absent devices are labelled "<name> (not connected)".
  - Choosing an item sends `UseDevice`, the same wiring as the Dictation submenu.
  - The GNOME extension adds `active_device` to the event kinds that trigger a refresh (indicator.js:416) and mirrors the submenu by hand.

- [ ] Write the failing tests in `view.rs`:
  - `au05_alone_has_no_device_submenu_and_the_same_header`: existing header tests unchanged.
  - `header_names_the_active_device`: "Siri Remote: battery 80%".
  - `device_submenu_lists_automatic_then_set_up_devices_with_the_active_marked`.
  - `old_daemon_status_reads_as_keypad`.
- [ ] Run `cargo test -p agentally-menubar`. Expected: FAIL.
- [ ] Implement in `view.rs`, then `tray.rs`, `mac.rs` (on the Mac) and `indicator.js`. Run `node --check` on the extension files.
- [ ] Run the tests. Expected: PASS. CI on Linux and the Mac.
- [ ] Check visually:
  - the tray in one `tools/vm` desktop;
  - GNOME through `tools/gnome-screenshot.sh agent`, with a status fixture that has two set-up devices;
  - the macOS menu bar.
  The AU05-only menus must be unchanged.
- [ ] Commit: "menus: name the active device; Device submenu when there is a choice".

### Task 11: Docs and changelog

**Files:**
- Modify: `CHANGELOG.md`, `README.md`, `docs/CONFIG.md`, `crates/agentally/src/config_guide.md`, `CLAUDE.md` (architecture: driver boundary, `au05.rs`, `selection.rs`)

- [ ] Add CHANGELOG `## Unreleased` lines:
  - device selection and `agentally device list/use`;
  - `[devices.<id>]` layouts;
  - `voice.source = "auto"` following the device;
  - the menus' Device submenu;
  - that nothing changes for AU05-only setups.
- [ ] Update docs/CONFIG.md and config_guide.md: the `[devices.<id>]` tables and the legacy AU05 tables. Keep `AGENT_PROMPT` verbatim and the recipes parsing (`cargo test -p agentally config_guide`).
- [ ] README: a short "Devices" section with the AU05 supported and the Siri Remote "in progress". No new screenshots.
- [ ] Run full CI. Commit: "docs: devices, per-device layouts, switching".

## Deferred to the step 4 plan (need a second driver)

- The Siri Remote driver (evdev/IOHID or the BLE library), its udev rules, and macOS Input Monitoring.
- Setup for a second device: choosing which device, marking it set up, and the menus' "Set up…" item for a present but not set-up device.
- `device use` running first-time steps for a device that isn't set up (until then it errors, as in Task 7).
- The wake-press measurement already recorded in Task 1, and grabbing new nodes as they appear.
