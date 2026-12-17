# Siri Remote Drivers Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** agentallyd drives the Siri Remote (A2540) on Linux and macOS (all thirteen buttons, battery on Linux), and `agentally device setup siri_remote` pairs and sets it up from the CLI and the menus.

**Architecture:** One platform-neutral module decodes the remote's 2-byte button report (0xFB) and tracks the connection; two thin platform drivers feed it: BlueZ GATT notifications over D-Bus on Linux (enable through `hidraw`), hidapi on macOS (with a per-device `hidutil` key mapping instead of seize). Setup is a CLI command that pairs (BlueZ Just Works agent on Linux, a shipped CoreBluetooth helper on macOS), then asks the daemon to activate the device and mark it set up on its first press.

**Tech Stack:** Rust 2021 workspace; `zbus` 5 (blocking API, already in `Cargo.lock` through the tray) on Linux; `hidapi` 2.6.7 through `agentally-hid`; IOKit `IOHIDCheckAccess`/`IOHIDRequestAccess` via `extern "C"`; `/usr/bin/hidutil`; Swift (CoreBluetooth) for the macOS pairing helper; GJS for the GNOME extension.

**Spec:** `docs/superpowers/specs/2026-12-16-multi-device-design.md` (sections "Siri Remote on Linux", "Siri Remote on macOS", "First-time setup of a device", "Menus", "API") and the protocol facts in `docs/devices/SIRI_REMOTE.md`. Fixtures: `fixtures/siri_remote/linux-gatt.txt`, `fixtures/siri_remote/macos-iohid.txt`.

## Global Constraints

- CI list (CLAUDE.md) passes before every commit: `cargo fmt --all --check`, `cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked`, `sh -n` on install.sh and packaging scripts, `python3 -m unittest discover -s examples/waybar -v`, `! grep -rnE 'sudo +[-]A' install.sh README.md docs packaging .github`.
- macOS-only code (`#[cfg(target_os = "macos")]`) is checked on the Mac: `rsync -az --exclude target --exclude build --exclude .git --exclude refs ./ <mac>:<dir>/` then `~/.cargo/bin/cargo clippy --workspace --all-targets --locked -- -D warnings` and `cargo test --workspace --locked` there. Never write the Mac's host name into the repository; only `ser9max` may appear.
- `agentally-api` changes are additive: new fields get `#[serde(default)]`; old clients must keep working with a new daemon and vice versa.
- No `sudo` with the `-A` flag in anything shipped (shipped scripts say plain `sudo`; CI greps for it).
- Every user-visible change gets a line under `## Unreleased` in CHANGELOG.md.
- Remote identity: Bluetooth vendor `0x004C`, product `0x0314`; Linux modalias prefix `bluetooth:v004Cp0314`; button report ID `0xFB`; enable = feature report `[0xF0, 0xAF]`.
- Button bitmap (report 0xFB, 2 bytes, bit set while held), from SIRI_REMOTE.md: byte 0: `0x01` tv, `0x02` volume_up, `0x04` volume_down, `0x08` select, `0x10` power, `0x20` siri, `0x40` back, `0x80` mute; byte 1: `0x01` play_pause, `0x02` up, `0x04` right, `0x08` down, `0x10` left. Control names are the catalog's (`agentally_api::devices::SIRI_REMOTE`).
- Pairing-mode advertisement: Apple manufacturer data (company `0x004C`) whose payload starts `07 0d ?? 14 03`; accept it only at RSSI ≥ −65 dBm.
- macOS key mapping: `UserKeyMapping` on services matching `{"VendorID":76,"ProductID":788}`, every source below mapped to `0xFF00000001`: `0xC00000080, 0xC00000042, 0xC00000043, 0xC00000044, 0xC00000045, 0x100000086, 0xC00000060, 0xC000000CD, 0xC00000004, 0xC000000E9, 0xC000000EA, 0xC000000E2, 0xC00000030`. Cleared with an empty list on release.
- A non-active remote is never held or remapped (anti-goal: grabbing a device agentally isn't driving).
- Copy: the CLI and menus call it "Siri Remote" (catalog name); pairing instructions say "hold Back (‹) + Volume Up for about 5 seconds, close to the computer; keep an Apple TV it knows unplugged".

## Review Focus

1. **Idle reconnects (Linux, about every 15 s).** Expected: no log line per reconnect, held controls released (`Input::Lost`), enable and subscribe repeated, and `present()` stays true across the gap (30 s bridge) so automatic choice and menus don't flicker. Pinned in Task 2 (`link_*` tests).
2. **Two buttons at once, released in either order.** Expected: one press per bit and one release per bit, never a release for a bit that wasn't set. Pinned in Task 1 (`chord_*` test).
3. **agentally stops or switches away on macOS.** Expected: the remote's buttons work as a media remote again (mapping cleared), and a remote that isn't active is never remapped. Pinned in Task 5 (`release_clears_the_mapping`, `probe_never_maps`).
4. **Input Monitoring off for Agentally on macOS.** The device opens but sends nothing, which would look "connected but dead". Expected: `status.device_error` says what to turn on, and setup prints it. Pinned in Task 5 (`access_error_*`) and Task 6 (setup prints `device_error`).
5. **Setup interrupted or no press.** Expected: the device is not marked set up, `device use` still refuses it with a message naming `agentally device setup siri_remote`, and the previous choice is restored. Pinned in Task 3 (`setup_without_a_press_*`) and Task 6.

---

### Task 1: Button decoder shared by both drivers

**Files:**
- Create: `crates/agentallyd/src/siri_remote.rs`
- Modify: `crates/agentallyd/src/lib.rs` (or `main.rs`, wherever modules are declared: `mod siri_remote;`)

**Interfaces:**
- Consumes: `crate::driver::Input`; `agentally_api::devices::SIRI_REMOTE`.
- Produces:
  - `pub const VENDOR: u16 = 0x004C; pub const PRODUCT: u16 = 0x0314; pub const REPORT_BUTTONS: u8 = 0xFB; pub const ENABLE: [u8; 2] = [0xF0, 0xAF];`
  - `pub const BITS: [(usize, u8, &str); 13]` in the bitmap order of Global Constraints.
  - `pub fn buttons(report: &[u8]) -> Option<[u8; 2]>`: accepts `[0xFB, b0, b1]` (hidapi, macOS) and `[b0, b1]` (GATT value, Linux); anything else `None`.
  - `pub fn decode(prev: [u8; 2], now: [u8; 2], out: &mut Vec<Input>)`: releases first, then presses, each in `BITS` order.

- [ ] **Step 1: Write the failing tests** in `siri_remote.rs` `mod tests`:
  - `every_bit_is_a_catalog_control`: each `BITS` name is `SIRI_REMOTE.control(name).is_some()`, names are unique, and all 13 catalog controls are covered.
  - `replays_the_linux_capture` and `replays_the_macos_capture`: read the fixture (`include_str!("../../../fixtures/siri_remote/…")`), take the `fb buttons` lines, parse the two hex bytes after `buttons`, feed `decode` from `[0, 0]`, and assert the presses in order equal `["select","up","down","left","right","back","tv","play_pause","siri","volume_up","volume_down","mute"]`, with each press followed by its release before the next press.
  - `chord_releases_each_bit_once`: `[0x08,0]→[0x08,0x02]` gives `[Press("up")]`; `→[0,0x02]` gives `[Release("select")]`; `→[0,0]` gives `[Release("up")]`.
  - `buttons_accepts_both_framings`: `buttons(&[0xFB,0x08,0x00]) == Some([0x08,0])`, `buttons(&[0x08,0x00]) == Some([0x08,0])`, `buttons(&[0xFC,1,2]) == None`, `buttons(&[1]) == None`.
- [ ] **Step 2:** `cargo test -p agentallyd siri_remote` fails (module missing).
- [ ] **Step 3:** Implement the constants and the two functions.
- [ ] **Step 4:** `cargo test -p agentallyd siri_remote` passes; full CI list passes.
- [ ] **Step 5:** Commit `siri_remote: decode the button report (shared by both drivers)`.

### Task 2: Connection tracking shared by both drivers

**Files:**
- Modify: `crates/agentallyd/src/siri_remote.rs`

**Interfaces:**
- Consumes: Task 1.
- Produces:
  - `pub const BRIDGE: Duration = Duration::from_secs(30);`
  - `pub enum LinkEvent { Connected(bool), Report([u8; 2]), Battery(u8) }`
  - `pub enum LinkAction { Enable, Subscribe }`
  - `pub struct Link { connected: bool, last_seen: Option<Instant>, held: [u8; 2], battery: Option<u8> }` with `Link::default()`, `pub fn on(&mut self, ev: LinkEvent, now: Instant, inputs: &mut Vec<Input>, actions: &mut Vec<LinkAction>)`, `pub fn present(&self, now: Instant) -> bool` (connected, or disconnected less than `BRIDGE` ago), `pub fn connected(&self) -> bool`, `pub fn battery(&self) -> Option<u8>`.

- [ ] **Step 1: Write the failing tests:**
  - `link_connect_asks_for_enable_then_subscribe`: `Connected(true)` → actions `[Enable, Subscribe]`, no inputs.
  - `link_reports_decode`: after connect, `Report([0x08,0])` then `Report([0,0])` → `[Press("select"), Release("select")]`.
  - `link_disconnect_while_held_is_lost_once`: held select, `Connected(false)` → inputs `[Lost]`, held cleared; a second `Connected(false)` adds nothing; the next `Report([0,0])` after reconnect adds no `Release`.
  - `link_reconnect_repeats_enable_and_subscribe`.
  - `link_present_bridges_idle_reconnects`: disconnected at t → `present(t+29s)` true, `present(t+31s)` false; never connected → false.
  - `link_battery_is_kept`: `Battery(82)` → `battery() == Some(82)`.
- [ ] **Step 2:** tests fail.
- [ ] **Step 3:** implement `Link`.
- [ ] **Step 4:** tests and CI list pass.
- [ ] **Step 5:** Commit `siri_remote: connection tracking (lost on disconnect, 30 s presence bridge)`.

### Task 3: Daemon side of setup (`device.setup`), `supported`, `device_error`

**Files:**
- Modify: `crates/agentally-api/src/lib.rs` (Request, KnownDevice, Status)
- Modify: `crates/agentallyd/src/hub.rs` (the `use_device` slot), `crates/agentallyd/src/server.rs` (dispatch), `crates/agentallyd/src/device.rs` (Devices, loop, publish_status), `crates/agentallyd/src/selection.rs` (`check_use` message)
- Test: in those files' `mod tests`; `crates/agentally-api` serde tests.

**Interfaces:**
- Produces (API, additive):
  - `Request::SetUpDevice { device: String }` with `#[serde(rename = "device.setup")]`. Reply `Message::Ok` once the device is active (not after the press); `Message::Error` for unknown ids or ids without a driver.
  - `KnownDevice.supported: bool` (`#[serde(default)]`): this daemon has a driver for it (`driver::has_driver`).
  - `Status.device_error: Option<String>` (`#[serde(default, skip_serializing_if = "Option::is_none")]`): why the active device gives no input although it may look connected; filled by the driver in `fill_status`.
- Produces (daemon): the hub slot carries `pub enum DeviceRequest { Use(String), SetUp(String) }` instead of the bare id. `Devices` gains `pending_setup: Option<&'static str>`. When the active driver reports `Input::Press(_)` and `pending_setup` equals its id: push the id to `remembered.set_up`, save, clear `pending_setup`, publish status.
- `selection::check_use` error for a device not set up: `"the {name} is not set up yet; run: agentally device setup {id}"`.
- Ruling: `device.setup` sets `choice = Device(id)` and switches like `device.use` but skips the set-up check; the press, not the request, marks it set up (spec: "one press seen").

- [ ] **Step 1: Write the failing tests:**
  - api: `device_setup_request_round_trips` (`{"type":"device.setup","device":"siri_remote"}` or whatever tag form `Request` uses, matching `device.use`'s), `known_device_without_supported_reads_false`, `status_without_device_error_reads_none`.
  - selection: `use_of_a_device_not_set_up_names_the_setup_command` (message equals the string above for `siri_remote`).
  - device.rs with the existing `Fake` driver: `setup_activates_and_marks_set_up_on_the_first_press` (after `SetUp("siri_remote")` the active kind is the Siri Remote fake, `set_up` lacks it; after a `Press`, `set_up` contains it); `setup_without_a_press_leaves_it_not_set_up` (switching away before any press: not set up, `pending_setup` cleared); `setup_of_an_unknown_or_driverless_device_is_an_error`.
- [ ] **Step 2:** tests fail.
- [ ] **Step 3:** implement; `publish_status` fills `supported` from `has_driver`; `server.rs` maps `Request::SetUpDevice` to the slot like `use_device` does.
- [ ] **Step 4:** tests and CI list pass.
- [ ] **Step 5:** Commit `device.setup: activate a device and mark it set up on its first press`.

### Task 4: Linux driver (BlueZ) and the udev rule

**Files:**
- Create: `crates/agentallyd/src/siri_remote_linux.rs`
- Modify: `crates/agentallyd/Cargo.toml` (`[target.'cfg(target_os = "linux")'.dependencies] zbus = { version = "5", default-features = false, features = ["async-io", "blocking-api"] }`, same as `agentally-menubar`)
- Modify: `crates/agentally-hid/src/lib.rs` (new `pub fn send_feature(vendor: u16, product: u16, report: &[u8]) -> Result<(), String>`: open the first hidapi device with that vendor and product, `send_feature_report`)
- Modify: `crates/agentallyd/src/driver.rs` (`has_driver`, `probe_for`, `driver_for` return the Siri Remote driver on Linux)
- Modify: `packaging/linux/70-agentally.rules`

**Interfaces:**
- Consumes: Tasks 1–3 (`Link`, `buttons`, `ENABLE`, `device_error`).
- Produces: `pub struct SiriRemote` implementing `Driver`, constructed by `SiriRemote::new(stop: Arc<AtomicBool>)` and `SiriRemote::probe()`; pure helpers `pub fn is_remote_modalias(m: &str) -> bool` and `pub fn report_reference(value: &[u8]) -> Option<(u8, u8)>` (report id, type; type 1 = input).
- Behaviour:
  - present (probe and active): `org.freedesktop.DBus.ObjectManager.GetManagedObjects` on `org.bluez`; a `org.bluez.Device1` with `Paired` and `Connected` true and `Modalias` matching (spec: present means connected); the active driver answers from `Link::present`, which bridges idle reconnects.
  - open: `Ok(false)` without a paired remote or without BlueZ on the bus; otherwise start one watcher thread (zbus blocking connection) that sends `LinkEvent`s over an mpsc channel: `Connected` from the device's `PropertiesChanged`, `Report` from the 0xFB characteristic's `Value` changes, `Battery` from `org.bluez.Battery1.Percentage`. Find the 0xFB characteristic among the device's `GattCharacteristic1` children with UUID `00002a4d-0000-1000-8000-00805f9b34fb` by reading each child descriptor with UUID `00002908-0000-1000-8000-00805f9b34fb` and matching `report_reference == Some((0xFB, 1))`; resolve again after each reconnect.
  - `LinkAction::Enable`: `agentally_hid::send_feature(VENDOR, PRODUCT, &ENABLE)`, retried every 0.5 s for up to 5 s after connect (the `hidraw` node appears shortly after the link). A permission error goes to `device_error` as `"cannot enable the Siri Remote: no access to its hidraw node (is the udev rule installed? run agentally setup again)"`, logged once.
  - `LinkAction::Subscribe`: `StartNotify` on the 0xFB characteristic.
  - poll: `recv_timeout(POLL)` on the channel, feed `Link::on`, append inputs. A dead watcher thread is `Err("Siri Remote: lost the Bluetooth service")`; a disconnect is not an error (Review Focus 1).
  - fill_status: `connected = link.connected()`, `battery` from `link.battery()` in the same shape the AU05 driver fills it, `device_error`.
  - release: `StopNotify`, stop the thread. Nothing else (nothing is grabbed on Linux).
- udev rule to append:
  ```
  # Siri Remote (Bluetooth 004C:0314): let the logged-in user send it the enable
  # report through its hidraw node; its input arrives over BlueZ.
  SUBSYSTEM=="hidraw", KERNELS=="0005:004C:0314.*", MODE="0660", TAG+="uaccess"
  ```

- [ ] **Step 1: Write the failing tests:** `modalias_matches_only_the_a2540` (`"bluetooth:v004Cp0314d0001"` true; `"bluetooth:v004Cp0315d0001"`, `"usb:v05ACp0314d0001"` false); `report_reference_reads_id_and_type` (`[0xFB,0x01]` → `Some((0xFB,1))`, `[0xF0,0x03]` → `Some((0xF0,3))`, `[]` → `None`).
- [ ] **Step 2:** tests fail.
- [ ] **Step 3:** implement the driver, `send_feature`, the `driver.rs` wiring (`cfg(target_os = "linux")`), and the rule.
- [ ] **Step 4:** tests and CI list pass. `udevadm verify packaging/linux/70-agentally.rules` (if available) reports no errors.
- [ ] **Step 5:** Commit `Siri Remote on Linux: BlueZ driver, enable through hidraw, udev rule`.

### Task 5: macOS driver (hidapi + key mapping)

**Files:**
- Create: `crates/agentallyd/src/siri_remote_macos.rs`
- Modify: `crates/agentallyd/src/siri_remote.rs` (pure `pub fn key_mapping_json(active: bool) -> String` and `pub const MATCHING: &str = r#"{"VendorID":76,"ProductID":788}"#;` so Linux CI tests them)
- Modify: `crates/agentally-hid/src/lib.rs` (macOS and Linux: `pub struct InputReader` with `pub fn open(vendor: u16, product: u16, usage_page: u16, usage: u16) -> Result<Option<InputReader>, String>` (`Ok(None)` when absent), `pub fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, String>`, and `pub fn present(vendor: u16, product: u16) -> bool`)
- Modify: `crates/agentallyd/src/driver.rs` (Siri Remote driver on macOS too)

**Interfaces:**
- Consumes: Tasks 1–3.
- Produces: `SiriRemote` (same name and constructors as Task 4, the other `cfg`), and pure `pub fn access_error(access: u32) -> Option<String>` (IOHIDAccessType: 0 granted → `None`; 1 denied, 2 unknown → `Some("Input Monitoring is off for Agentally: turn it on in System Settings > Privacy & Security > Input Monitoring, then run agentally stop and agentally start")`).
- Behaviour:
  - present: `agentally_hid::present(VENDOR, PRODUCT)`.
  - open: if `access_error(IOHIDCheckAccess(1))` is `Some`, call `IOHIDRequestAccess(1)` once per process (shows macOS's prompt for Agentally), set `device_error`, return `Ok(false)`. Else open the buttons device (usage page `0x0C`, usage `0x01`); on success run `/usr/bin/hidutil property --matching MATCHING --set key_mapping_json(true)` and feed `Link::on(Connected(true))` (ignore its actions: macOS enables the remote itself).
  - poll: `read(buf, 20)`; `buttons()` → `LinkEvent::Report`; a read error means the remote went away: `Link::on(Connected(false))`, drop the reader, return `Ok(())` and reopen (and map again) on the next `open` (the loop calls `open` when `!is_open()`). Re-applying on every open covers reconnects.
  - fill_status: `connected`, `device_error`; no battery (spec: "or shows no battery").
  - release: `hidutil … --set key_mapping_json(false)`, drop the reader. Probes never call `hidutil`.
  - The `hidutil` call goes through a `fn(&[&str]) -> Result<(), String>` field (default: `std::process::Command`) so tests record calls.
- Ruling: hidapi's default exclusive open is kept (it is harmless and matches the tested capture); seize is not relied on.

- [ ] **Step 1: Write the failing tests** (in `siri_remote.rs`, run on Linux): `key_mapping_maps_all_thirteen_to_nothing` (parse `key_mapping_json(true)` with `serde_json`; 13 entries; sources equal the Global Constraints list; every destination `0xFF00000001`); `key_mapping_off_is_empty` (`{"UserKeyMapping":[]}`); `access_error_only_when_not_granted` (0 → None, 1 and 2 → the exact text). In `siri_remote_macos.rs` (run on the Mac): `release_clears_the_mapping` and `probe_never_maps`, with a recording runner.
- [ ] **Step 2:** tests fail.
- [ ] **Step 3:** implement; `extern "C" { fn IOHIDCheckAccess(request: u32) -> u32; fn IOHIDRequestAccess(request: u32) -> bool; }` linked against IOKit (`#[link(name = "IOKit", kind = "framework")]`).
- [ ] **Step 4:** CI list passes on Linux; on the Mac, clippy and tests pass (Global Constraints).
- [ ] **Step 5:** Commit `Siri Remote on macOS: hidapi driver, key mapping while active`.

### Task 6: `agentally device setup <id>` with pairing

**Files:**
- Create: `crates/agentally/src/setup_device.rs` (flow), `crates/agentally/src/pair_linux.rs` (BlueZ agent and discovery)
- Move: `tools/siriremote_mac_pair.swift` → `packaging/macos/agentally-siri-pair.swift` (`git mv`), and add `--exit-when-paired` (exit 0 after the Battery Level subscribe succeeds, printing `{"event":"paired"}`; exit 1 on timeout; exit 2 when Bluetooth access is not authorized)
- Modify: `packaging/macos/build-app.sh` (compile it into `Contents/MacOS/agentally-siri-pair` with `swiftc -O … -Xlinker -sectcreate -Xlinker __TEXT -Xlinker __info_plist -Xlinker <plist>`; the plist carries `NSBluetoothAlwaysUsageDescription`), `packaging/macos/Info.plist` (`NSBluetoothAlwaysUsageDescription`: "Agentally pairs the Siri Remote.")
- Modify: `crates/agentally/Cargo.toml` (Linux-only `zbus`, same line as Task 4), `crates/agentally/src/main.rs` (`DeviceAction::Setup { device: String, #[arg(long)] window: bool, #[arg(long, hide = true)] pause: bool }`), `crates/agentally/src/device.rs` (`use_device` on a not-set-up device), `crates/agentally/src/presstest.rs` (`pub fn wait_for(path: &PathBuf, device: &str, timeout: u64) -> Result<u8, String>`: like `run`, counting only `Event::Control { device, pressed: true }` from that device; same exit codes)

**Interfaces:**
- Consumes: Task 3 (`Request::SetUpDevice`, `KnownDevice.supported`, `Status.device_error`), Tasks 4–5 (daemon drivers).
- Produces: `pub fn run(path: &PathBuf, id: &str, pause: bool) -> Result<(), String>`, `pub fn window(path: &Path, id: &str) -> Result<(), String>` (opens a terminal running `agentally device setup <id> --pause`, like `configure::summary_window`); `pair_linux::pair(timeout: Duration) -> Result<(), String>`; pure `pub fn pairing_advert(company: u16, data: &[u8], rssi: i16) -> bool` in `pair_linux.rs`.
- Flow for `siri_remote`:
  1. Read `status`. If the daemon is not running: `"agentallyd is not running; start it with agentally start"`. If it lacks `supported` for the id: `"this agentallyd cannot drive the Siri Remote yet; update agentally"`.
  2. If the remote is not `present`: print the pairing copy (Global Constraints), then pair: Linux `pair_linux::pair(60 s)`; macOS run `<current_exe dir>/agentally-siri-pair --seconds 60 --exit-when-paired` and map exit 2 to `"allow Bluetooth for Terminal (or Agentally) in System Settings > Privacy & Security > Bluetooth, then run this again"`.
  3. Send `device.setup`. Wait up to 10 s for status to show it `present`; print `device_error` if set.
  4. `"Press any button on the Siri Remote."` then `presstest::wait_for(path, id, 30)`. On a press: `"Siri Remote set up; agentally drives it now."` On none: print `device_error` if set, restore the previous choice with `device.use` (from the status read in step 1: `"auto"` if `status.device.automatic`, else `status.device.id`; nothing if no device was active), and fail with `"no press seen from the Siri Remote; the device is not set up"`.
  5. `--pause`: wait for Enter before exiting (window mode).
- For `au05`: run the same thing as `agentally setup`.
- Ruling: `agentally setup` itself stays as it is (AU05 only, nothing new asked: anti-goal). The spec's "asks which device the first time if more than one is present" is deferred until a second device can be present before setup; the Siri Remote cannot, since pairing is part of its setup.
- `pair_linux::pair`: register an `org.bluez.Agent1` object (capability `"NoInputNoOutput"`, methods accept everything) with `AgentManager1.RegisterAgent` and `RequestDefaultAgent`; `Adapter1.SetDiscoveryFilter({"Transport": "le"})`, `StartDiscovery`; on `InterfacesAdded` or `PropertiesChanged` of a `Device1` whose `ManufacturerData[0x004C]` and `RSSI` pass `pairing_advert`: `StopDiscovery`, `Pair`, set `Trusted = true`, `Connect`. Already paired (a `Paired` device with the remote's modalias): return `Ok(())` at once. Unregister the agent on every exit path.
- `device use <id>` on a set-up-less device: when stdin is a terminal, run `setup_device::run`; otherwise return the daemon's error.

- [ ] **Step 1: Write the failing tests:** `pairing_advert_needs_the_remote_and_a_strong_signal` (`(0x004C, [07 0d 02 14 03 02 11 22 33 44 55 66 4a 4c 4b], -50)` true; same at `-70` false; company `0x0075` false; `07 19 …` (AirPods-style) false; data shorter than 5 bytes false); `setup_window_runs_setup_with_pause` (args `["device","setup","siri_remote","--pause"]`); `wait_for_counts_only_that_device` (a `Control` press from `au05` is ignored, one from `siri_remote` counts; use the `press_label` test style already in `presstest.rs`).
- [ ] **Step 2:** tests fail.
- [ ] **Step 3:** implement; `sh -n` and a dry read of `build-app.sh`.
- [ ] **Step 4:** CI list passes; on the Mac, `packaging/macos/build-app.sh` builds and `Contents/MacOS/agentally-siri-pair` exists and prints `{"event":"bluetooth",…}` when run with `--seconds 1`.
- [ ] **Step 5:** Commit `agentally device setup: pair the Siri Remote and set it up on its first press`.

### Task 7: "Set up …" in the three menus

**Files:**
- Modify: `crates/agentally-menubar/src/view.rs` (and its tests), `crates/agentally-menubar/src/tray.rs`, `crates/agentally-menubar/src/mac.rs`, `crates/agentally-menubar/src/edit.rs` (the command), `packaging/gnome-shell/agentally@agentally/indicator.js`

**Interfaces:**
- Consumes: `KnownDevice.supported`, `set_up`, `active` (Task 3); `agentally device setup <id> --window` (Task 6).
- Produces: `DeviceMenu.setup: Vec<SetupItem>` with `pub struct SetupItem { pub id: String, pub label: String }`, label `format!("Set up {}…", name)`. The "Device" submenu shows when any device is set up and not active **or** any device is `supported && !set_up`. Set-up items follow the device items after a separator. Ruling: an AU05-only user on a new daemon now sees "Device ▸ Set up Siri Remote…"; this is how the remote is found, and it asks nothing until clicked.

- [ ] **Step 1: Write the failing tests** in `view.rs`: `setup_item_for_a_supported_device_not_set_up` (AU05 active and set up, Siri Remote supported and not set up → submenu shown, `setup == [SetupItem { id: "siri_remote", label: "Set up Siri Remote…" }]`); `no_setup_item_from_an_old_daemon` (`supported` false everywhere → `devices == None` as today); `no_setup_item_once_set_up`.
- [ ] **Step 2:** tests fail.
- [ ] **Step 3:** implement in `view.rs`, render in `tray.rs` and `mac.rs`, run the command through `edit.rs` like "Show settings…"; mirror in `indicator.js` (`node --check` it).
- [ ] **Step 4:** CI list passes; `node --check packaging/gnome-shell/agentally@agentally/indicator.js`; Mac clippy passes.
- [ ] **Step 5:** Commit `Menus: Set up <device>… for supported devices not set up yet`.

### Task 8: Docs and CHANGELOG

**Files:**
- Modify: `docs/API.md` (`device.setup`, `KnownDevice.supported`, `Status.device_error`), `README.md` (a short "Siri Remote" section: setup command, permissions on macOS, what the buttons do by default per `default.toml`), `docs/devices/SIRI_REMOTE.md` (status line: supported since this version; how the drivers work, in two sentences each), `CLAUDE.md` (replace "The Siri Remote has a default layout but no driver yet" with where its drivers live), `CHANGELOG.md` (`## Unreleased`: Siri Remote support on Linux and macOS; `agentally device setup`; "Set up …" menu item; udev rule addition means Linux users of the .deb get it on upgrade, `install.sh` users re-run `./install.sh`).
- Check: `AGENT_PROMPT` untouched; no Mac host name (`git grep -n` for it returns nothing); no `sudo` with `-A`.

- [ ] **Step 1:** write the docs.
- [ ] **Step 2:** CI list passes.
- [ ] **Step 3:** Commit `Docs: Siri Remote support`.

### Task 9: Hands-on checks (controller with the user; no subagent)

- [ ] Linux (`ser9max`): branch daemon through the runtime drop-in (memory: hardware-test-swap), rule installed (`sudo install -m 0644 packaging/linux/70-agentally.rules /etc/udev/rules.d/ && sudo udevadm control --reload-rules && sudo udevadm trigger`), Mac's bond removed first. `agentally device setup siri_remote` pairs, the press test passes; every button gives its default action (`agentally monitor` shows `siri_remote <control>`); idle 2 minutes then press: works, journal has no per-reconnect lines; battery shows in `agentally status` and the GNOME menu; `agentally device use au05` and back; AU05 behaves as before.
- [ ] macOS: branch app over the installed one (memory: hardware-test-swap); remove the Mac's existing pairing first (System Settings → Bluetooth → Forget). "Set up Siri Remote…" from the menu bar opens Terminal, pairs, prompts for Input Monitoring for Agentally if needed; press test passes; volume buttons change the volume through agentally (if `VolumeUp` via CGEvent keycode 72 does nothing, fix `cgevent.rs` to post `NSSystemDefined` media-key events, NX_KEYTYPE_SOUND_UP/DOWN/MUTE = 0/1/7, in its own commit with a test of the mapping); `agentally stop` → the remote's buttons act on macOS again (mapping cleared); remote sleeps and wakes → buttons still kept from macOS.
- [ ] Restore both installed versions; record results in the ledger and SIRI_REMOTE.md.
