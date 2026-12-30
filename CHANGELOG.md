# Changes

## Unreleased

- Supports the wireless SikaiCase PicoKey through its 2.4 GHz receiver, on
  Linux and macOS, as the same `picokey` device as the wired one (its wired
  mode, by cable, already worked as a wired PicoKey). On Linux it needs the
  updated udev rule (a new install or update brings it).
- The PicoKey's knob presses: by default a press shows the most urgent
  agent in Orca (then the next), a double press switches dictation between
  typing and Orca, and turning it while pressed is Page Up and Page Down,
  as on the AU05. No no longer has a double tap, so its Escape is instant.

## 0.3.23

- Supports the wired SikaiCase PicoKey over USB on Linux and macOS
  (`picokey`; set it up with `agentally device setup picokey`). Push-to-talk
  is voice input, Yes submits, No is Escape and the knob moves Up and Down.
  While it is the active device its keys no longer reach the desktop. It has
  no lights agentally can drive, and only its factory key settings are
  recognised. On Linux it needs the updated udev rule (a new install or
  update brings it). The wireless PicoKey, with a 2.4 GHz receiver, is not
  supported yet.
- macOS: if agentallyd stopped unexpectedly while the Siri Remote was the
  active device, the remote's buttons stayed silenced in macOS until it
  reconnected. agentallyd now gives them back when it starts.

## 0.3.22

- `agentally device remove <id>` (and **Remove …** in the menus) takes a
  device off this computer: it unpairs the Apple TV Siri Remote (on macOS
  through Bluetooth settings), so it can be set up on another computer.
- `device.remove` in the socket API removes a device from this computer
  (see `agentally device remove`).
- Setting up the Apple TV Siri Remote on Linux while another remote is
  paired offers to replace it.
- On Linux, an Apple TV Siri Remote unpaired elsewhere (Bluetooth settings,
  `bluetoothctl remove`) is no longer listed as set up; agentally switches to
  another device.
- The README's screenshot shows the Device submenu, with **Remove …**.

## 0.3.21

- Siri Remote setup on Linux says when a remote is nearby but not in pairing
  mode (it still remembers another host). The Waybar example names the active
  device.
- **Apple TV Siri Remote (2nd generation) support** on Linux and macOS: its buttons
  run the actions of `[devices.siri_remote]`, and the battery shows on
  Linux. Pair it with `agentally device setup siri_remote`. On Linux the
  udev rule gives access to the remote's hidraw node: .deb users get it on
  upgrade, `install.sh` users re-run `./install.sh`. On macOS allow Input
  Monitoring and Bluetooth for Agentally; while the remote is the active
  device agentally keeps its buttons from macOS. While it is active the
  menus count it as connected also when it sleeps between presses, and
  follow its connection and battery as they change.
- The menus' **Device** submenu offers **Set up Apple TV Siri Remote…** (after a
  separator) while a device agentallyd can drive is not set up yet; it
  opens a terminal running `agentally device setup siri_remote`.
- `agentally device setup siri_remote` pairs an Apple TV Siri Remote (on Linux
  through BlueZ with a Just Works agent, which GNOME's Bluetooth settings
  cannot do; on macOS through a helper in the app, which asks for the
  Bluetooth permission), makes it the active device and marks it set up on
  its first press (it asks for a tap on the Siri button, which does
  nothing by default); with no press it goes back to the device before,
  or to automatic.
  `agentally device use siri_remote` typed in a terminal does the same
  while the remote is not set up.
  `agentally device setup au05` runs `agentally setup`.
- `agentally status` shows the active Apple TV Siri Remote's connection, battery
  and why it gives no input, if it does not (macOS: Input Monitoring is
  off; Linux: no access to its hidraw node); that reason is also one of the
  menus' problems, which `agentally fix` hands over. `status` and
  `monitor` show a battery without a voltage (the Apple TV Siri Remote's) as `80%`,
  not `80% 0 mV, charging unknown`.
- `voice.source = "auto"` follows the active device: the AU05's own
  microphone while it is active, the system's default input otherwise.
- `agentally device list` and `agentally device use <id|auto>` show and
  choose the device agentally drives; `agentally status` names it
  (`device: Ulanzi Vibekey AU05 (automatic)`), `agentally check` runs the keypad's
  checks only when the AU05 is active, and the setup press test names the
  control by its label on any device.
- `agentally config summary --device auto` means the active device, and
  `--window` honours `--device`.
- The menus' first line names the active device (**Apple TV Siri Remote: battery
  80%**, **Ulanzi Vibekey AU05: battery 80%**), and the **Device** submenu (shown
  once there is a choice) switches between them: **Automatic**, then each
  device set up, marked when active and "(not connected)" when absent.
- `[devices.<id>]` gives each device its own layout: `bindings.<control>`,
  `voice_cancel`, `lights.<state>` (devices with lights) and
  `[profiles.<name>.devices.<id>.bindings.<control>]`, with a default Siri
  Remote layout. The old AU05 tables (`[bindings.*]`, `[lights.*]`,
  `[device]`, `voice.cancel`, `[profiles.<name>.bindings.*]`) keep
  meaning the AU05; setting one both ways is an error. Nothing changes for
  a keypad alone. The Apple TV Siri Remote's driver is described above.
- `device.use` and the `active_device` and `control*` events in the socket
  API ([docs/API.md](docs/API.md)); `connected` and the `device` and
  `battery` events describe the active device, and its `device_error` is
  a `device` problem; the daemon remembers the choice in
  `$XDG_STATE_HOME/agentally/devices.json`. Choosing the device already
  active changes nothing and no longer discards dictation.
- One name per device everywhere it is named: **Ulanzi Vibekey AU05** (`au05`)
  and **Apple TV Siri Remote** (`siri_remote`), in the menus, `status`,
  `device list`, setup and the config guide; the menus no longer say
  "Keypad". The ids and config tables are unchanged.
- A tray or menu bar still running from before the upgrade keeps working
  but re-reads the status on each key press until it is restarted (at the
  next login, or `agentally stop` then `agentally start`).
- GNOME no longer shows "battery null%" when the keypad reports no
  percent; it says "Ulanzi Vibekey AU05: connected", as the tray and macOS menu do.
- On macOS, VolumeUp, VolumeDown and Mute bindings change the volume (they
  were sent as ordinary keys, which macOS ignores), and PlayPause, Next and
  Previous now control media playback (they were skipped).

## 0.3.20

- The menus say where dictation goes (**Dictation: types at the cursor**,
  **…goes to the waiting agent in Orca**) and switch it in a submenu,
  with the config's choice offered back after a switch. Before, only the
  knob's double-tap and `agentally voice deliver` did, out of sight.
- A model per coding agent: `[coding_agents.configure]` sets the model
  Configure opens each agent with, `[coding_agents.fix]` the one Fix uses
  (unset: the configure model), e.g. `claude = "opus"` for fixing. Any
  name the agent's `--model` takes; "" keeps the agent's own default.
- macOS: `agentally setup` sets up speech-to-text again. Since 0.3.15 it
  stopped at "speech-to-text … Bootstrap failed: 5: Input/output error"
  whenever it also installed hooks: the hooks step reused the variable
  holding the launch agent's path, so the launch agent was written to a
  file named after the last agent (such as `copilot`) in the folder setup
  ran from. That file can go. Setup and the app installer also wait now
  for a running speech-to-text server to stop before starting it again
  (it took 2 s on trust; one still loading its model takes longer).
- docs/COMPARISON.md is gone.

## 0.3.19

- pi's and opencode's agentally plugins keep up with updates: when one is
  from another agentally version, `agentally hook` rewrites it at the
  agent's next session start (the agent loads it at the start after that).
  Until then `agentally hooks status` and `agentally check` call it
  "outdated" and say so; `agentally hooks install <agent>` does it at
  once. Before, only `agentally setup` rewrote them, so the 0.3.18 pi fix
  did not reach existing installs.
- `agentally setup` gets the job done instead of leaving a list: at a
  terminal it ends by asking you to tap the keypad's top key (proof that
  the keypad, its radio link and the receiver work; Enter skips it), and
  when a check fails it offers to open your coding agent on the spot to
  find the cause and fix it with you (`agentally fix`). On a first setup
  it offers to open the agent to set up the keys with you, instead of
  printing a prompt to paste.
- `agentally check` has a config section: a config file that does not
  apply now fails the check (it was only a line in the log, and the check
  said "all checks passed").
- `tools/vm/vm.sh create NAME gnome`: a GNOME test machine (Ubuntu's
  minimal desktop, auto-login), for the top-bar extension.

## 0.3.18

- Each agent in the top-bar, tray and menu-bar menus says why it is in its
  state and how long ago: "asks to run Bash · just now", "running Read ·
  2 min ago", "finished its turn · 12 min ago". An agent that reported
  working and then nothing for `working_stale_s` says "went quiet while
  working" instead of turning idle without a word, and one seen only
  through Orca says so ("waiting for you, says Orca"). `agentally sessions`
  shows the same; `--json` gives every field. API: sessions have `reason`
  and `event`, hook requests may carry `tool` (docs/API.md).
- agentally notices hooks that do not report. `agentally hook` notes each
  run, so `agentally hooks status` (and `agentally check`) say when each
  agent's hooks last reported, or "no report yet"; `--json` for programs.
  When Orca sees an agent start working and its hooks say nothing within
  90 s, the menus say "Codex hooks are not reporting (Orca saw it work in
  web-shop)" until one of its hooks reports.
- `agentally fix`, and **Fix with Claude Code…** under any problem in the
  menus: opens your coding agent asked to get the job done, not to report:
  find the root cause (from `agentally check`, status, sessions, hooks and
  the log), say what it found and what it would change, wait for your OK,
  apply it and check that it worked. `agentally fix --guide` is the guide it
  follows: how to work, the rules, and the known problems with their causes
  and fixes, then what is wrong now. Add what you noticed:
  `agentally fix the lights ignore Codex`. Claude Code may run the
  read-only commands without asking; every change still asks.
- The menus list every problem agentallyd sees (config not applied, key
  actions off, input devices not held, silent hooks), one line each, with
  one "Fix with …" for all; status has them as `problems`.
- `agentally check` ends with `agentally fix` when a check fails, and its
  Orca line counts the agents Orca reports (it always said none).
- `agentally config agent --fix` is now `agentally fix`.
- Typed in a terminal, `agentally fix` and `agentally config agent` run the
  coding agent right there; from the menus they still open a terminal.
- GNOME: the top bar loads an updated menu by itself, within seconds of
  the package install, instead of at the next login. Log out and back in
  once after this update to get there; a broken file keeps the menu that
  runs.
- A pi session run with `pi -p` no longer comes back as "done" for 10
  minutes after it ended: pi's last two events could overtake each other.
  agentallyd now ignores a hook state that arrives within 5 s of its
  session's end, for every agent, and the pi extension sends its events in
  order (`agentally setup` or `agentally hooks install pi` rewrites it).

## 0.3.17

- **Quit agentally** in the top-bar, tray and menu-bar menus, and
  `agentally stop`: stops agentallyd and the speech-to-text server until
  the next login (freeing the speech model's ~500 MB) and closes the menus;
  the keypad goes back to its own keys. `agentally start` starts everything
  again without logging in again, and on Linux so does **Agentally** in the
  app list. "Hide until next login" stays, for hiding the icons only.
- The speech-to-text server lives as long as agentallyd: on Linux
  `agentally-whisper.service` is now part of `agentallyd.service` and
  wanted by it, so it starts, stops and restarts with the daemon instead
  of on its own at login (the package moves an enabled one over).
- The config guide tells coding agents how to change the speech model
  (`agentally setup --model …`).
- **Configure with Claude Code…** in the menus replaces "Edit config…":
  it opens your coding agent in a terminal, in the config folder, asked to
  run the config guide, list what you can change and what you have set,
  and ask what you want. **Coding agent** in the menus (or
  `agentally config agent --choose NAME`) picks Claude Code, Codex, pi,
  Gemini CLI or Qwen Code; otherwise it is the agent you used last.
  Claude Code may run `agentally config …` without asking. A config error
  in the menu comes with **Fix with …**. Same from the command line:
  `agentally config agent [NAME] [--fix] [--list]`. The file stays
  editable by hand: `agentally config edit`.
- **Show settings…** in the menus and `agentally config summary`: what
  every key and knob gesture does, per-application profiles, lights, voice
  and timing, in words, with your own settings marked "(yours)".
- The menus show agentally's version, note a menu older than agentallyd
  ("log in again to update it"), and show an available update.
- Two installs at once no longer mix versions. On macOS the install
  (`agentally update`, install.sh) refuses to run while another is running;
  and `agentally update` checks the installed version again after you
  answer, so a question left waiting does not put an older release over a
  newer one installed meanwhile (seen on 2026-12-13: the app's files were
  0.3.16 while the 0.3.17 programs ran).

## 0.3.16

- The socket API is documented and versioned: [docs/API.md](docs/API.md)
  lists the stable requests, status and session fields and events (API 1),
  the compatibility rules (within a version changes only add; clients skip
  what they do not know) and which requests are internal. `ping`, `status`
  and `subscribed` now carry `"api": 1`; agentallyd 0.3.15 and older speak
  the same API 1 without the field. `agentally ping` says "API 1".
- examples/waybar: a Waybar module on the socket API (a mark per agent in
  its state's colour, the keypad and sessions in the tooltip), standard
  library Python, tested in CI against a fake agentallyd.
- Configure agentally by asking your coding agent. Paste
  ``Run `agentally config guide` and help me set up my Ulanzi AU05 keypad.``
  into Claude Code, Codex or any other agent and say what you want. `agentally config
  guide` is written for agents: the rules (only the settings that change,
  check every edit, ask before changing the keypad or the hooks), how to
  check their work, recipes, and this computer's setup with your current
  settings. Every recipe in it is tested against the config parser.
  `agentally setup` ends with the prompt.
- `agentally config check --json`: whether the file is valid and whether
  the running agentallyd applied it (it waits for the daemon's reload after
  a fresh save); exits 1 if the file is invalid.
- `agentally config edit` opens the config file in the desktop's text
  editor, first creating it with comments only (no settings, so later
  default changes still reach you). The top-bar, tray and menu-bar menus
  have **Edit config…** for it.
- The menus show a config file that was not applied (`Config not applied:
  …`, the setting and the problem); agentallyd now sends a `config` event
  each time it reads the file, so they update at once.
- Clients skip events they do not know (`agentally monitor`, the tray and
  the menu bar), instead of the tray showing agentallyd as gone. A tray
  started before this update still does that, for a few seconds after each
  config change, until the next login.
- The commented defaults (`agentally config defaults`) had the macro example
  under the profiles section; it is back under `[macros]`.
- `agentally fix-lights`, when no step helps, now says to unplug the
  charging cable before turning the keypad off and on: with the cable in,
  the power switch does not turn it off (seen twice on 2026-12-13, when the
  receiver never saw it go offline and the lights stayed dark).

## 0.3.15

- Hooks for five more agents: Gemini CLI, Qwen Code, Factory Droid, GitHub
  Copilot CLI and opencode (a plugin, for opencode 1.18.29 and later and
  opencode 2; older opencode would not start with it, so the install
  refuses), with default `[hooks.*]` tables. `agentally setup` installs
  them for each agent found, one agent's failure no longer stopping it;
  `agentally uninstall` removes them. Copilot's commands end in `|| true`:
  Copilot refuses a tool call when a pre-tool hook fails, as it would if
  agentally were removed and the hooks left behind. Tested against Qwen
  Code 0.29.10, Gemini CLI 0.73.0 and opencode 1.19.6 and 2.5.1 driven by
  a fake model; Droid and Copilot, which need accounts, only from their
  documentation. Gemini and Qwen send nothing when you interrupt a turn,
  so it shows working until your next prompt.
- A new hook table value, `settle`: a working session becomes idle, other
  states stay. Droid's `idle_prompt`, sent once a session has been at rest
  for a minute, settles, so a turn you stop, which sends no Stop, does not
  show working for half an hour.
- `agentally hook` also reads `sessionId`, as Copilot's notifications have it.
- Sway and Hyprland: tray icons bring agents outside Orca to the front
  through the compositor's IPC (`swaymsg`, `hyprctl`), switching workspace
  and taking a window out of Sway's scratchpad when needed. Neither runs
  the login autostart, so `agentally setup` and `agentally check` say which
  line to add to the compositor's config. In swaybar, which lays tray icons
  out by when they appeared, the icons now read in ID order too. swaybar
  shows no tray menus (it leaves menus to the program, which draws none);
  Waybar does.

## 0.3.14

- Tray icons bring an agent that is not in Orca to the front too: a left
  click on its icon, or its line in the menu, raises the window it runs in
  (its terminal or editor), as on GNOME and macOS. Of several windows of
  one process (a terminal that runs all its windows from one process), the
  one whose title has the agent's folder. On KDE Plasma (Wayland or X11)
  through a KWin script, on X11 desktops (Cinnamon, XFCE, MATE...) through
  the window manager; minimised windows come back. Not yet on other Wayland
  desktops. `agentally-tray --raise PID[,PID...] [FOLDER]` does the same
  from a terminal, to try it out.

## 0.3.13

- Tray menus show every agent's mark in its state's colour. An agent that
  cannot be brought to the front (not in Orca) had its line disabled, and
  trays fade a disabled line's icon, so a done agent's green mark turned
  grey.

## 0.3.12

- Tray icons on Linux desktops other than GNOME (KDE Plasma, Cinnamon,
  XFCE, and others with StatusNotifierItem trays): the new `agentally-tray`
  shows one icon per agent, up to six, then "+N", with the same marks,
  menu and legend as the GNOME top bar and the macOS menu bar. A left click
  brings an agent in Orca to the front; a right click opens the menu. It
  starts at login from `/etc/xdg/autostart` (not on GNOME, which has the
  extension); `agentally setup` starts it right away and `agentally check`
  reports it. Tested on KDE Plasma 6, Cinnamon and XFCE in virtual
  machines.
- The package and the Mac app ship the licences of the Rust crates compiled
  in (`/usr/share/doc/agentally/RUST-DEPENDENCIES`,
  `Agentally.app/Contents/Resources/RUST-DEPENDENCIES.txt`).
- macOS 27: the menu bar's menu shows each agent's mark in front of its
  entry again. macOS 27 hides menu item images unless the item asks for
  them.
- The README shows the KDE Plasma tray under the GNOME and macOS
  screenshots, which moved to `docs/screenshots/`.

## 0.3.11

- `agentally device` shows the breathing speed: the current state's and,
  when a state sets its own, the keypad's own (`2 of 6, 3.3 s per breath
  now; the keypad's own 4 of 6, 1.3 s per breath`).
- `agentally-menubar --demo` shows made-up agents instead of the daemon's,
  for screenshots. The README now has the macOS menu bar next to the GNOME
  top bar.

## 0.3.10

- Breathing speed per state: `speed = 1..6` in `[lights.<state>]`, from
  one breath in 4.3 s (1) to 0.5 s (6); the keypad's own is 4 (1.3 s). For
  example a slow knob while working and a quick pulse while an agent waits.
  States without one use the keypad's own speed, which agentallyd puts
  back when it stops or when `speed` leaves the config. Measured with the
  camera: the record's per-LED "breathing level" is the period
  ([LIGHTS.md](docs/LIGHTS.md)).
- `agentally device --json` reports each LED's breathing level.

## 0.3.9

- "Vibe Key", Ulanzi's trademark, is gone from our own names and messages:
  the service is "Agentally daemon for the Ulanzi AU05 keypad", and the
  receiver error, the Ulanzi Studio warning and the crate descriptions say
  "AU05" or "the keypad". The dictation prompt keeps the word so it is
  spelled right when you say it.
- Building from source on macOS 27 works again (`install.sh --build`,
  `packaging/macos/build-app.sh`). Its linker (ld-27106) writes libraries
  with chained fixups that dyld refuses to load, which stopped the build at
  Rust's compile-time plugins; the build now links without them. Release
  builds still run on macOS 13.3 and later.

## 0.3.8

- Clicking any agent in the top-bar or menu-bar menu brings it to the
  front, not only agents in Orca. agentallyd records which process
  reported each session (its hook, pi's extension) and the processes above
  it; the GNOME extension activates the window of the nearest one (by
  title when a terminal has several windows), the macOS menu bar app
  activates its app and, in Terminal and iTerm2, picks the tab on the
  agent's terminal (macOS asks once to allow controlling them). Sessions
  carry `pids` and `tty` in the socket API. Agents without a window
  (started over SSH) stay greyed out.

## 0.3.7

- macOS menu bar indicator: the same marks as the GNOME top bar (shape =
  which agent, colour = its state, ID inside) and the same menu (keypad
  battery, every agent, click to bring an Orca terminal to the front).
  `agentally-menubar` in Agentally.app, started at login; "Hide until next
  login" in its menu removes it until then. `agentally check` reports it.
- A `sessions` event whenever an agent session appears, ends or changes
  state, kind, folder or terminal, so both indicators update at once
  instead of within 30 seconds when the most urgent state stays the same.

## 0.3.6

- Top bar: each agent's ID sits inside its mark, so the marks take less
  room. IDs are one character: 1–9, then A–Z, then a–z. The menu uses the
  same marks, and `agentally sessions` the same IDs; sessions carry it as
  `mark` in the socket API.

## 0.3.5

- Per-state LED brightness: `brightness = 0..20` in `[lights.<state>]`, e.g.
  a dim knob while working and full brightness while an agent waits. States
  without one use the keypad's own brightness (`agentally device set
  brightness`), which also comes back when agentallyd stops or the setting
  is removed. Only the per-LED values change, so the keypad's own setting
  stays on it for every computer.

## 0.3.4

- Top bar: one mark per agent instead of one dot for all. The shape says
  which agent (circle Claude Code, square Codex, triangle pi, diamond
  anything else), the colour its state, and a number which one: the lowest
  free number when the session appears, kept until it ends, in fixed order.
  More than six show as "+N". The menu lists the sessions by number with
  the same marks, and a legend. Log out and back in once after updating.
- Each session now has that number (`n`) and its kind of agent (`agent`) in
  `agentally sessions` and the socket's `sessions` reply. An agent seen
  through Orca before its own hooks report keeps its number.

## 0.3.3

- `agentally -h` shows each command's full description again, now
  wrapped to the terminal's width and aligned, instead of only its first
  sentence.

## 0.3.2

- Clearer `--help`: one line per command in the list, the details under
  `agentally <command> --help`, wrapped to the terminal's width (up to
  100 columns) and aligned. `setup` and `uninstall` list their options
  (`--no-voice`, `--model NAME`, `--all`, `--yes`); `--socket` is shown
  under "Global options".

## 0.3.1

- `agentally uninstall` removes agentally cleanly: its hooks in Claude
  Code, Codex and pi (other hooks stay, each file backed up), the GNOME
  extension, the services, on macOS the app, login agents, links, signing
  keychain and permissions, and on Linux the package. Settings and speech
  models stay unless `--all`; it asks first unless `--yes`. Also clears
  what is left from the name vibekey.

## 0.3.0

- **New name: Agentally** (was vibekey), so the project no longer uses
  Ulanzi's product name and says what it is for: your AI coding agents.
  The commands are `agentally` and `agentallyd`, the package `agentally`,
  the repository `jacob-huang/agentally`.
- Updating carries everything over:
  - The Debian package replaces `vibekey`; each user's enabled services and
    speech-to-text settings move to `agentallyd.service` and
    `agentally-whisper.service`.
  - On first start the config, state and model directories move from
    `…/vibekey` to `…/agentally`, with a link left at the old path.
  - `vibekey` stays as a link to `agentally` for a few releases, so hooks
    and scripts written before keep working. So do the `VIBEKEY_*`
    variables in your commands and `$VIBEKEY_SOCKET`.
  - Run `agentally setup` once: it rewrites the Claude Code and Codex hooks
    in place, replaces the pi extension (`vibekey.ts` becomes
    `agentally.ts`) and switches the GNOME extension (now
    `agentally@agentally`; log out and back in once).
  - Codex asks you to trust the rewritten hooks again under `/hooks`.
  - macOS: `Agentally.app` replaces `Vibekey.app`, so macOS asks for the
    Accessibility and Microphone permissions once more.
- Machines on 0.2.x cannot update themselves to 0.3.0 (they look for the old
  file names): install it once with the one-line installer.

## 0.2.11

- GNOME top-bar indicator, in the extension `vibekey setup` already turns
  on: a dot in the colour of the most urgent agent state (amber waiting,
  red error, blue working, green done, purple listening, grey idle; hollow
  when the receiver or the daemon is missing). Its menu shows the keypad's
  battery and every agent session; clicking one in an Orca terminal brings
  that terminal to the front. Log out and back in once after updating.
- Socket: `{"cmd":"orca.show","handle":"…"}` brings a listed session's Orca
  terminal to the front.

## 0.2.10

- pi coding agent: `vibekey hooks install pi` (run by `vibekey setup` when
  `~/.pi/agent` exists) writes a small pi extension that reports pi's
  state to the keypad: working, waiting when an extension asks you
  something, done, error, and idle after Esc.

## 0.2.9

- Codex hooks: `vibekey hooks install codex` (run by `vibekey setup` when
  `~/.codex` exists) reports Codex's state to the keypad directly, as
  Claude Code's hooks do: no 5 s polling delay, and a permission request
  shows waiting at once. Codex asks you to trust the new hooks once
  (`/hooks` in Codex). `vibekey hooks status` and `vibekey check` show
  whether each agent's hooks are installed.

## 0.2.8

- `vibekey device` shows the settings stored on the keypad, and
  `vibekey device set` changes one: microphone noise reduction, standby and
  sleep delays, lights mode (active, on, off) and brightness. Each change is
  read back from the keypad; a value it already has is not written again.

## 0.2.7

- Linux: the package no longer starts vibekeyd for every account on the
  computer, service accounts included. `vibekey setup` turns it on for the
  user who runs it. Updating keeps it on for accounts that ran the setup
  before and stops it for the others.
- macOS: `vibekey check` again shows only the log since the daemon's last
  start (0.2.6 broke this when it added times to the log).
- A daemon that starts after one that could not reach the keypad no longer
  calls that an unclean shutdown.

## 0.2.6

- macOS: each line in `~/Library/Logs/vibekey/vibekeyd.log` starts with the
  local date and time, so the log shows when the receiver arrived and left.
  On Linux the journal already did this and nothing changes.

## 0.2.5

- `vibekey fix-lights`: for a keypad whose lights stay dark although it works
  otherwise. It tries the known software fixes one at a time, asks after each
  whether the lights are back, and saves what the keypad reported to a file.
  Run it before turning the keypad off and on.
- macOS: the installer opens the Accessibility settings and waits until Vibekey
  is allowed; vibekeyd then restarts by itself.
- macOS 26: when the keypad's keyboard interface cannot be opened because the
  permission is missing, `vibekey check` says so. vibekeyd also tries again
  every 10 seconds.

## 0.2.4

- macOS 26 and earlier: the installer stopped with "no identity found" while
  signing the app. Run the installer again; nothing needs cleaning up.

## 0.2.3

- GNOME extension: setup turned it on in the wrong place when `gsettings`
  came from Homebrew or Conda. If per-application bindings do not work, run
  `vibekey setup` once.
- `vibekey check` reports the GNOME extension.

## 0.2.2

- Linux: the update question is a dialog. GNOME did not show the buttons of
  the notification used before.

## 0.2.1

- The Linux installer works without a graphical password helper.
- It no longer prints apt's list of unrelated packages.
- Clearer message when the GitHub CLI cannot read its login (a Mac over SSH).

## 0.2.0

- One-line install on Ubuntu/Debian and macOS, with nothing to compile.
- vibekey looks for new releases once a day and asks before installing one;
  `vibekey update` does it by hand.
- `vibekey setup` and `vibekey check` replace the separate scripts.
- The local speech-to-text server is part of the package.
- macOS support.
