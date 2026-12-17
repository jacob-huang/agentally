# Removing a Device Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `agentally device remove <au05|siri_remote>` (and **Remove <name>…** in the menus) takes a device out of agentally on this computer and unpairs it, so it can be set up on another computer. Setup replaces a different paired remote on request. On Linux, a remote unpaired some other way goes back to "not set up" on its own.

**Architecture:** The daemon owns the device lifecycle: an additive `device.remove` request unpairs through the driver (two new `Driver` methods with no-op defaults), takes the device off the set-up list and switches away if it was active. The same path runs when a Linux driver reports that BlueZ lists no paired remote. The CLI asks for confirmation and, on macOS, walks the user through Bluetooth settings before sending `device.remove`. The menus gain a Remove item that opens that CLI in a terminal.

**Tech Stack:** Rust workspace (zbus 5 blocking for BlueZ, clap, serde), GJS for the GNOME extension, AppKit (objc2) for the macOS menu bar.

**Spec:** `docs/superpowers/specs/2026-12-17-device-remove-design.md`

## Global Constraints

- One user, one active device, one device per device type (one AU05, one Siri Remote) on a computer.
- Device names come from the catalog (`agentally_api::devices`: "Ulanzi Vibekey AU05", "Apple TV Siri Remote"); ids `au05`, `siri_remote` don't change.
- API changes are additive: the new request is `{"cmd":"device.remove","device":"<id>"}`; after a successful remove or cleanup the daemon publishes the status, then the existing `active_device` event (no new event kind).
- Every BlueZ method call uses `MethodFlags::NoAutoStart`. A BlueZ that does not answer must never count as "not paired".
- Removing the AU05 while it is the only set-up device is refused: "agentally needs a device that is set up; set up another one first."
- Confirmation text: "Remove the {name} from this computer? It stops working here until you set it up again. [y/N]". `--yes` skips it. No TTY and no `--yes` is an error.
- Final text: "Done. On the other computer: agentally device setup {id}, or Set up {name}… in its menu."
- The three menus are kept in step by hand: GNOME extension, tray (`tray.rs`), macOS menu bar (`mac.rs`), all rendered from `view.rs` (the GNOME extension mirrors its rules).
- Every user-visible change gets a line under `## Unreleased` in CHANGELOG.md. Shipped files never contain `sudo` with the `-A` flag. No host name other than `ser9max` in the repo.
- CI (run before every commit): `cargo fmt --all --check`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked`; `for f in install.sh packaging/*.sh packaging/*/*.sh; do sh -n "$f"; done`; `python3 -m unittest discover -s examples/waybar -v`; `! grep -rnE 'sudo +[-]A' install.sh README.md docs packaging .github`. macOS-only code is checked on the Mac (rsync, then clippy and tests there, see CLAUDE.md "Testing beyond unit tests").

## Review Focus

1. Removing the remote while it is active and connected on Linux: the daemon must not keep following it or pick it again (Automatic), and the AU05 (if set up) becomes active. Test: Task 1 `remove_active_switches_to_another_set_up_device`.
2. Bluetooth off or bluetoothd restarting: the remote must stay set up. Test: Task 2 `no_bluez_answer_is_not_unpaired`.
3. A remove while a `device.setup` of the same device waits for its first press: the press must not mark it set up again. Test: Task 1 `remove_drops_a_pending_setup`.
4. macOS: `system_profiler` may not list a remote paired through CoreBluetooth at all; Remove must then wait for Enter, never report success without the user's step. Test: Task 3 `macos_wait_needs_enter_when_not_listed`.
5. Remove from the menu with an older daemon that doesn't know `device.remove`: the user sees "update agentally", not a raw error. Test: Task 3 `old_daemon_remove_says_update`.

---

### Task 1: The daemon removes a device

**Files:**
- Modify: `crates/agentally-api/src/lib.rs` (Request), `docs/API.md`
- Modify: `crates/agentallyd/src/selection.rs`, `crates/agentallyd/src/hub.rs`, `crates/agentallyd/src/server.rs`, `crates/agentallyd/src/driver.rs`, `crates/agentallyd/src/device.rs`
- Modify: `CHANGELOG.md`

**Interfaces:**
- Produces:
  - `Request::RemoveDevice { device: String }`, serde `"device.remove"`, answered like `device.use` (`Message::Ok` or `Message::Error`).
  - `DeviceRequest::Remove(String)` in hub.rs.
  - `selection::check_remove(id: &str, r: &Remembered, has_driver: &dyn Fn(&str) -> bool) -> Result<&'static DeviceKind, String>`.
  - `Remembered::forget(&mut self, id: &str)`: drops `id` from `set_up` and `recent`; a `Choice::Device(id)` becomes `Choice::Auto`.
  - `Driver` trait gains two defaulted methods: `fn unpair(&mut self) -> Result<(), String> { Ok(()) }` (unpair this device in the OS, if paired) and `fn unpaired(&self) -> bool { false }` (the OS answered at the last look and lists no paired unit).
  - `Devices::remove(&mut self, id, driver, controls, hub) -> Result<(), String>` and `Devices::forget_unpaired(&mut self, driver, controls, hub) -> bool`.

- [ ] **Step 1: Write the failing tests**
  - agentally-api: `remove_device_request_json`: `Request::RemoveDevice { device: "siri_remote".into() }` serialises to `{"cmd":"device.remove","device":"siri_remote"}` and back.
  - selection.rs:
    - `check_remove_needs_a_set_up_device`: `siri_remote` not in `set_up` → `Err` containing "is not set up"; unknown id → `devices::unknown_device` text.
    - `check_remove_refuses_the_last_au05`: `set_up == ["au05"]` → `Err("agentally needs a device that is set up; set up another one first.")`; `set_up == ["au05","siri_remote"]` → `Ok(AU05)`.
    - `forget_drops_the_device_and_its_choice`: after `forget("siri_remote")`, not in `set_up` or `recent`, and `Choice::Device("siri_remote")` became `Choice::Auto`; `Choice::Device("au05")` is left alone.
  - device.rs (with the existing `Fake` drivers):
    - `remove_active_switches_to_another_set_up_device`: both set up, remote active and chosen → after `DeviceRequest::Remove("siri_remote")`, the AU05 is active, choice is Auto, and the remote's fake logged `unpair` then `release`.
    - `remove_inactive_keeps_the_active_device`: AU05 active, remote set up → remote removed, AU05 still active with no switch logged; the remote's probe logged `unpair`.
    - `remove_drops_a_pending_setup`: `SetUp("siri_remote")` then `Remove("siri_remote")` → a later `Input::Press` from the remote leaves it not set up.
    - `failed_unpair_changes_nothing`: the fake's `unpair` returns `Err("bluez said no")` → the request returns that error; the remote is still set up and active.
    - `unpaired_set_up_device_is_forgotten`: remote set up and active, its fake reports `unpaired() == true` → `forget_unpaired` returns true, the remote is no longer set up, the AU05 is active, and nothing called `unpair`.
    - `unpaired_ignores_devices_not_set_up`: `unpaired() == true` for a remote that isn't set up → returns false, nothing changes.

- [ ] **Step 2: Run them to verify they fail**
  Run: `cargo test -p agentally-api remove_device_request_json; cargo test -p agentallyd remove_ unpaired_ check_remove forget_`
  Expected: compile errors (`RemoveDevice`, `check_remove`, `forget`, `unpair` undefined).

- [ ] **Step 3: Implement**
  - API variant next to `SetUpDevice`, with a doc comment. server.rs routes it like `UseDevice`, into `DeviceRequest::Remove`.
  - `Devices::request` handles `Remove(id)`. Order:
    1. `check_remove`.
    2. Clear `pending_setup` if it names `id`.
    3. Unpair through the active driver if it is `id`, else through its probe (made with `new_probe` if missing). An `Err` returns at once with nothing changed.
    4. `remembered.forget(id)`, then save.
    5. If `id` was active: `use_choice(self.remembered.choice.clone(), …)`. A choice with nothing to run releases the driver and the loop waits, as today.
    6. Log `device: {name} removed`.
  - `forget_unpaired` checks the set-up devices: the active driver's `unpaired()` or its probe's. For each one that reports it:
    - log `device: the {name} is no longer paired; it is not set up any more`;
    - run steps 2, 4 and 5 (no unpair);
    - return true if anything changed.
  - The run loop calls `forget_unpaired` once per `STATUS_EVERY` in every branch (driver open, driver not open, nothing to drive). When it returns true, it publishes the status, then `Event::ActiveDevice`, like the request path does.
  - The `Fake` driver gains a configurable `unpair` result and `unpaired` flag, and logs `unpair`.
  - docs/API.md: document `device.remove` next to `device.setup` (what it does, its errors, the `active_device` event after it).
  - CHANGELOG: "`device.remove` in the socket API removes a device from this computer (see `agentally device remove`)."

- [ ] **Step 4: Run them to verify they pass**
  Run: the commands from Step 2.
  Expected: PASS. Then run the full CI list.

- [ ] **Step 5: Commit**
  `git commit -m "agentallyd: device.remove, and forgetting a device the OS no longer pairs"`

### Task 2: The Linux remote unpairs itself and reports when BlueZ lists none

**Files:**
- Modify: `crates/agentallyd/src/siri_remote_linux.rs`

**Interfaces:**
- Consumes: the `Driver::unpair` and `Driver::unpaired` defaults from Task 1.
- Produces:
  - `fn paired_remotes(objects: &ManagedObjects) -> Vec<(OwnedObjectPath /*adapter*/, OwnedObjectPath /*device*/)>` (pure).
  - `fn unpaired_answer(objects: &zbus::Result<ManagedObjects>) -> bool` (pure): `Ok` and `find_remote` is `None` → true; an `Err` → false.

- [ ] **Step 1: Write the failing tests**
  - `paired_remotes_lists_each_with_its_adapter`: two objects, a paired remote under `/org/bluez/hci0` and an unpaired one → exactly `[("/org/bluez/hci0", "/org/bluez/hci0/dev_…")]`.
  - `no_bluez_answer_is_not_unpaired`: `unpaired_answer(&Err(zbus::Error::Failure("x".into())))` is false.
  - `bluez_without_a_paired_remote_is_unpaired`: an `Ok` map with no paired remote → true; with one → false.

- [ ] **Step 2: Run them to verify they fail**
  Run: `cargo test -p agentallyd paired_remotes unpaired_answer no_bluez_answer bluez_without`
  Expected: compile errors.

- [ ] **Step 3: Implement**
  - `SiriRemote` gets a field `unpaired: bool`. It is set from `unpaired_answer` wherever the driver already reads `managed_objects`: in `present()` for the probe and the not-open driver, and in `open()` when it finds no remote. It is cleared when a remote is found.
  - `unpair()` takes a fresh `managed_objects`. For each entry of `paired_remotes`, it calls `org.bluez.Adapter1.RemoveDevice(device)` on the adapter with `NoAutoStart`. It closes its own watcher first if open. Errors come back as `"cannot unpair the {name}: {e}"`.
  - `unpaired()` returns the field.

- [ ] **Step 4: Run them to verify they pass**
  Run: the command from Step 2.
  Expected: PASS. Then run the full CI list.

- [ ] **Step 5: Commit**
  `git commit -m "Siri Remote on Linux: unpair through BlueZ, notice when it is no longer paired"`

### Task 3: `agentally device remove`

**Files:**
- Create: `crates/agentally/src/remove_device.rs`
- Modify: `crates/agentally/src/main.rs` (DeviceAction), `crates/agentally/src/setup_device.rs` (share the terminal window)
- Modify: `README.md` (a short "Moving a device to another computer" section), `CHANGELOG.md`

**Interfaces:**
- Consumes: `Request::RemoveDevice` from Task 1.
- Produces:
  - `DeviceAction::Remove { device: String, yes: bool, window: bool, pause: bool /*hidden*/ }`.
  - `remove_device::run(path: &PathBuf, id: &str, yes: bool, pause: bool) -> Result<(), String>` and `remove_device::window(path: &Path, id: &str) -> Result<(), String>`.
  - Shared helper in setup_device.rs: `pub fn window_running(path: &Path, args: Vec<String>) -> Result<(), String>` (the body of today's `window`, with the args passed in). `window` calls it with the setup args.
  - Pure fns:
    - `confirmed(answer: &str) -> bool` (`y`/`yes`, case-insensitive, trimmed);
    - `bluetooth_lists_remote(json: &str) -> bool`: true if any entry under `device_connected` or `device_not_connected` of `SPBluetoothDataType[0]` has `device_vendorID` "0x004C" and `device_productID` "0x0314" (case-insensitive);
    - `done_message(kind: &DeviceKind) -> String`.

- [ ] **Step 1: Write the failing tests** (remove_device.rs)
  - `confirmed_accepts_yes_only`: "y", " Yes\n" → true; "", "n", "yess" → false.
  - `bluetooth_lists_remote_by_vendor_and_product`:
    - a JSON with one `device_not_connected` entry `{"DJ7…": {"device_vendorID":"0x004C","device_productID":"0x0314"}}` → true;
    - with only `0x200F` → false;
    - malformed JSON → false.
  - `done_message_names_the_setup_command`: for SIRI_REMOTE == "Done. On the other computer: agentally device setup siri_remote, or Set up Apple TV Siri Remote… in its menu."
  - `macos_wait_needs_enter_when_not_listed`: through a pure `fn wait_plan(listed_at_start: bool) -> WaitPlan`: `false` → `WaitPlan::EnterOnly`; `true` → `WaitPlan::UntilGoneOrEnter`.
  - `old_daemon_remove_says_update`: through `fn remove_error(e: &str) -> String`: an error containing "unknown variant `device.remove`" (what an older daemon answers; check `server.rs`'s parse error text) → "this agentallyd does not know device.remove; update agentally". Other errors pass through unchanged.
  - `no_tty_needs_yes`: `fn needs_confirmation(yes: bool, tty: bool) -> Result<bool, String>`: (false, false) → `Err("add --yes to remove without asking")`; (true, _) → `Ok(false)`; (false, true) → `Ok(true)`.

- [ ] **Step 2: Run them to verify they fail**
  Run: `cargo test -p agentally remove_device`
  Expected: compile errors.

- [ ] **Step 3: Implement `run`**
  1. Look up the device; one that isn't set up gets the same text as the daemon's.
  2. Confirm (Global Constraints text).
  3. On macOS with `siri_remote`:
     - open `x-apple.systempreferences:com.apple.BluetoothSettings` with `/usr/bin/open`;
     - print "Forget the remote there: click ⓘ next to it, then Forget This Device.";
     - read `/usr/sbin/system_profiler SPBluetoothDataType -json` every 2 s, while a thread waits for Enter;
     - follow `wait_plan`, with the prompt "Press Enter once it is forgotten (or if it is not listed).";
     - stop after 120 s with `Err("the Apple TV Siri Remote is still paired in Bluetooth settings; it stays set up")`.
  4. Send `device.remove`; errors go through `remove_error`.
  5. Print `done_message`.
  6. With `--pause`, wait for Enter before exiting, as setup does.

  `window` opens `device remove <id> --pause`, plus `--socket` when not the default, through `window_running`.
  - README: "Moving a device to another computer": `agentally device remove siri_remote` here, then setup there; on macOS the Bluetooth settings step.
  - CHANGELOG: "`agentally device remove <id>` (and **Remove …** in the menus) takes a device off this computer: it unpairs the Apple TV Siri Remote (on macOS through Bluetooth settings), so it can be set up on another computer."

- [ ] **Step 4: Run them to verify they pass**
  Run: `cargo test -p agentally remove_device`, then the full CI list.
  Expected: PASS. Check the macOS code on the Mac (clippy and tests).

- [ ] **Step 5: Commit**
  `git commit -m "agentally device remove: confirm, unpair (Bluetooth settings on macOS), remove"`

### Task 4: Setup replaces a different paired remote (Linux)

**Files:**
- Modify: `crates/agentally/src/pair_linux.rs`, `crates/agentally/src/setup_device.rs` (Linux path), `CHANGELOG.md`

**Interfaces:**
- Produces:
  - `pub fn advert_identity(data: &[u8]) -> Option<String>` (pure): for a pairing-mode advert `07 0d 02 14 03 02 <6 bytes> …`, the 6 bytes as "AA:BB:CC:DD:EE:FF" (upper-case hex, in order); otherwise `None`.
  - `pub fn watch_other(paired: &str, timeout: Duration) -> Result<Option<String /*device path*/>, String>`: discovery until a pairing-mode remote (byte rules of `pairing_advert`, RSSI ≥ −65) whose `advert_identity` differs from `paired` (case-insensitive) shows up.
  - `pub fn replace(old_address: &str, new_path: &str) -> Result<(), String>`: `RemoveDevice` of the old remote (`NoAutoStart`), then the existing `bond` on the new one.

- [ ] **Step 1: Write the failing tests**
  - `advert_identity_reads_bytes_6_to_11`: the captured advert `07 0d 02 14 03 02 58 0a d4 ab 52 5b 4a 4c 4b` → `Some("58:0A:D4:AB:52:5B")`. Byte 2 = 0x00 → `None`. Too short → `None`.
  - `other_remote_differs_from_the_paired_one`: through `fn is_other(identity: &str, paired: &str) -> bool`: equal ignoring case → false; different → true.

- [ ] **Step 2: Run them to verify they fail**
  Run: `cargo test -p agentally advert_identity other_remote`
  Expected: compile errors.

- [ ] **Step 3: Implement**
  - In setup's Linux path, when `pair_linux::paired()` gives an address:
    - print "A remote is already paired ({address}): press any button on it. To set up a different remote instead, put that one in pairing mode.";
    - run the press wait and `watch_other` on two threads into one channel; the first answer wins.
  - A press: as today.
  - Another remote: ask "Replace the paired remote {address} with this one? [y/N]" (same `confirmed`, `--yes` does not apply).
    - On yes: `replace`, then the press test, as for a new pairing.
    - On no: print "Nothing changed." and end with success.
  - macOS keeps today's flow.
  - CHANGELOG: "Setting up the Apple TV Siri Remote on Linux while another remote is paired offers to replace it."

- [ ] **Step 4: Run them to verify they pass**
  Run: the command from Step 2, then the full CI list.
  Expected: PASS.

- [ ] **Step 5: Commit**
  `git commit -m "Siri Remote setup on Linux: replace a different paired remote"`

### Task 5: Remove in the three menus

**Files:**
- Modify: `crates/agentally-menubar/src/view.rs`, `crates/agentally-menubar/src/tray.rs`, `crates/agentally-menubar/src/mac.rs`, `crates/agentally-menubar/src/edit.rs`
- Modify: `packaging/gnome-shell/agentally@agentally/indicator.js`, `CHANGELOG.md`

**Interfaces:**
- Consumes: `agentally device remove <id> --window` from Task 3.
- Produces:
  - `DeviceMenu.remove: Vec<SetupItem>` (same item type), with labels "Remove {name}…", for each known device with `supported && set_up`;
  - `edit::remove_device(id: &str)` running `device remove <id> --window`.

- [ ] **Step 1: Write the failing tests** (view.rs, tray.rs)
  - `remove_items_for_set_up_supported_devices`: AU05 and remote both supported and set up → `remove` labels `["Remove Ulanzi Vibekey AU05…", "Remove Apple TV Siri Remote…"]` in catalog order.
  - `no_remove_item_from_an_old_daemon`: `supported: false` → `remove` is empty.
  - tray: the Device submenu shows a separator, then the remove items after the set-up items.

- [ ] **Step 2: Run them to verify they fail**
  Run: `cargo test -p agentally-menubar remove`
  Expected: compile errors.

- [ ] **Step 3: Implement**
  - view.rs builds `remove`. The submenu shows when the old condition holds or `remove` is non-empty.
  - Order: device items, a separator, set-up items, then a separator and the remove items, if any.
  - tray.rs and mac.rs render it. mac.rs uses a `removeDevice:` selector with the same index-tag pattern as `setUpDevice:`.
  - indicator.js mirrors the rule: `known.filter(d => d.supported && d.set_up)`, label `Remove ${d.name}…`, `runAgentally(['device', 'remove', d.id, '--window'])`. Add the remove ids to the rebuild key.
  - `node --check` the extension. Check mac.rs on the Mac.
  - CHANGELOG: covered by Task 3's line (the menus are named there). Add nothing unless the wording needs it.

- [ ] **Step 4: Run them to verify they pass**
  Run: `cargo test -p agentally-menubar remove`, the full CI list, `node --check packaging/gnome-shell/agentally@agentally/indicator.js`, and clippy and tests on the Mac.
  Expected: PASS.

- [ ] **Step 5: Commit**
  `git commit -m "Menus: Remove <device>… in the Device submenu"`

### Task 6: Hands-on check (controller, with the user)

Not for a subagent. With the release build swapped in (see the hardware-test notes):
- **Linux:**
  - `agentally device remove siri_remote` while the remote is active: confirmation, the AU05 becomes active, BlueZ no longer lists the remote, and the menu shows **Set up Apple TV Siri Remote…**.
  - Set it up again.
  - Forget it in GNOME's Bluetooth settings: within a few seconds the remote is no longer set up.
  - Set it up again.
  - With the remote active, `systemctl restart bluetooth` (needs root): the remote stays set up.
  - With the remote active, suspend and resume the computer: the remote stays set up.
- **macOS:**
  - pair the remote with the Mac and set it up;
  - **Remove Apple TV Siri Remote…** from the menu bar: Bluetooth settings open, and Remove notices the forgotten entry (check that `system_profiler` lists the remote; if not, the Enter path);
  - put back the user's choice of where the remote lives.
- Not checked on hardware: replacing with a second remote (only one remote exists). The unit tests from Task 4 cover it.
