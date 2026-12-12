# Ulanzi AU05 Vibe Key: open driver plan and design for Linux and macOS

Dec 8, 2026 · @Jacob Huang

## Summary

The AU05 protocol is learnable, and most of it has already been learned: at least ten community projects have reverse-engineered the device since launch. The work left is verification, a few protocol gaps, and the integration layer, which no existing project covers for both Claude Code and Orca.

- **Inputs need no driver.** The dongle enumerates as a standard keyboard, mouse wheel and microphone. Only the voice key needs raw HID reading.
- **Control goes over one vendor HID channel.** Report `0x55`, 64-byte frames, TEA-encrypted with a fixed key shared by every unit. Key slots, lighting, microphone, power and battery all live there.
- **Recommended approach:** do not start from a blank capture. Adopt an existing MIT-licensed protocol implementation, confirm it against your own unit, then build a small daemon (`agentallyd`) with a local socket API that Claude Code hooks and an Orca adapter talk to.
- **Largest unknown:** how much of the LED matrix is host-controllable. Community tools expose four LED channels with solid and breathing effects; custom status colours in Work mode are reported as unsupported by one project.
- **Effort:** a usable Linux build in roughly two to three weekends; macOS adds permission handling and signing.

This plan assumes "orca.dev" means Orca by Stably (onOrca.dev, `stablyai/orca`), the desktop workspace for running Claude Code and other CLI agents in parallel worktrees.

## What is known about the device

Facts below come from Ulanzi's product page and community READMEs. None has been checked against a physical unit for this plan; Phase 0 does that.

| Area | What is reported | Source |
| --- | --- | --- |
| Link | 2.4 GHz USB-C dongle only; no Bluetooth; dongle USB ID `fff1:00dd` | [Ulanzi](https://www.ulanzi.com/products/au05-vibe-key-ai-voice-input-keypad-i018), [vibekey-linux](https://github.com/henrycondon/vibekey-linux) |
| Controls | Three keys (voice, confirm, cancel) and a knob with press | [Ulanzi](https://www.ulanzi.com/products/au05-vibe-key-ai-voice-input-keypad-i018) |
| Factory key output | Confirm = Enter, cancel = Escape, knob press = PrintScreen, knob turn = mouse wheel | [vibekey-driver](https://github.com/jimmibram/vibekey-driver) |
| Voice key | HID report ID `0x03`, usage `0x01`; OS keyboard drivers ignore it, so it must be read from raw HID | [ulanzi-vibekey](https://github.com/kubja/ulanzi-vibekey) |
| Microphone | Appears to the OS as a standard microphone | [vibekey-linux](https://github.com/henrycondon/vibekey-linux) |
| Vendor channel | HID usage page `0xFFFC`, report `0x55`, 64-byte frames, 32-round TEA, one fixed key for all units | [vibekey-mac](https://github.com/juansebsol/openvibe-vibekey-mac), [vibekey-elements](https://github.com/bemble/vibekey-elements) |
| On-device bindings | Six slots (three keys, knob press, knob right, knob left), up to four keys per slot, stored in firmware | [au05ctl](https://github.com/kenwjj/au05ctl) |
| Lighting | Modes: Work, All-On, Power-Saving; four LED channels with solid, breathing, off, automatic | [Ulanzi](https://www.ulanzi.com/products/au05-vibe-key-ai-voice-input-keypad-i018), [vibekey-elements](https://github.com/bemble/vibekey-elements) |
| Other settings | Noise reduction (off, low, medium, high), standby and sleep delays, battery level | [vibekey-elements](https://github.com/bemble/vibekey-elements), [halokey](https://github.com/jiangzhuo/halokey) |
| Idle behaviour | Dongle disconnects and reconnects about every 4 seconds unless a host holds its HID channels open; a 0.8 s "host online" heartbeat keeps the device out of standby | [ulanzi-vibekey](https://github.com/kubja/ulanzi-vibekey), [vibekey-elements](https://github.com/bemble/vibekey-elements) |
| Vendor software | Ulanzi Studio (Windows 10+, macOS 12+); installs Claude Code and Codex hooks to drive status lighting | [Ulanzi](https://www.ulanzi.com/products/au05-vibe-key-ai-voice-input-keypad-i018), [vibekey PR](https://github.com/ehurrn/vibekey/pull/1) |

### Existing projects worth reading first

| Project | Platform | Stack | Covers |
| --- | --- | --- | --- |
| [halokey](https://github.com/jiangzhuo/halokey) | Linux working; macOS and Windows compile but untested on hardware | Rust, Tauri 2 | Protocol crate, HID transport, daemon, key table, lighting, mic, power |
| [vibekey-elements](https://github.com/bemble/vibekey-elements) | macOS 13+ | Swift | Pure-Swift TEA, LED channels, `vibekey hook <state>` for agent status |
| [vibekey-mac](https://github.com/juansebsol/openvibe-vibekey-mac) | macOS | Swift | Menu bar app, CLI with raw and decoded monitors, codec self-test from captured frames |
| [au05ctl](https://github.com/kenwjj/au05ctl) | Tested on Windows | Python, hidapi | Read and write key slots; wire format in `docs/PROTOCOL.md` |
| [ulanzi-vibekey](https://github.com/kubja/ulanzi-vibekey) | Linux, macOS, Windows | Python | Voice key capture, Whisper dictation, keepalive; `docs/hardware_protocol.md` |
| [open-vibekey](https://github.com/coopjz/open-vibekey) | Ubuntu, X11 | Python, web UI | Key mapping, push-to-talk, per-app profiles, lighting modes |
| [vibekey-driver](https://github.com/jimmibram/vibekey-driver) | Linux (Omarchy) | Python, no dependencies | hidraw reader, evdev grab, battery |

Five state an MIT licence; the licences of vibekey-mac and vibekey-driver were not checked. Two further protocol write-ups are cited by these projects but were not opened for this plan: `MrCroxx/olanzi` and `arumwu/vibekey-lite`.

## Protocol discovery

The method is to read what others documented, confirm it on your own unit, then capture Ulanzi Studio only for the gaps. Each step produces an artefact kept in the repo.

1. **Read the three protocol write-ups.** `docs/02-protocol-notes.md` in halokey, `docs/PROTOCOL.md` in au05ctl (includes the TEA key) and `docs/hardware_protocol.md` in ulanzi-vibekey. Output: one merged `PROTOCOL.md` with every claim marked confirmed, unconfirmed or conflicting.
2. **Dump the descriptors.** On Linux: `lsusb -v -d fff1:00dd`, `usbhid-dump`, and `hid-recorder` on each hidraw node. On macOS: `ioreg -r -c IOUSBHostDevice -l` and `hidutil list`. Output: the interface map (keyboard, consumer, mouse, vendor `0xFFFC`, audio) and the audio format.
3. **Record the input side passively.** Run `hid-recorder` and `evtest` while pressing each control. Confirm the voice key report (`0x03`, usage `0x01`) and the factory key codes. Reproduce the 4-second reconnect loop and confirm that holding the HID nodes open stops it.
4. **Decode the vendor channel with existing tools.** Run halokey's `monitor --heartbeat` or vibekey-mac's `raw` and `monitor`. Send read-only queries first: status, battery, versions, key table. Save decrypted frames as test fixtures.
5. **Capture Ulanzi Studio for the gaps.** Run Studio in a Windows VM under QEMU/KVM with the dongle passed through, and capture on the Linux host with `usbmon` and Wireshark. Change one setting per capture and label it. A small script decrypts report `0x55` payloads so captures can be diffed in plaintext.
6. **Capture the Claude Code status path.** With Studio's hooks installed, run a Claude Code session and capture the frames sent on prompt, tool use, permission request and stop. Read the hook commands Studio wrote into `~/.claude/settings.json` to see how it is told about each event. This is the fastest route to the Work-mode lighting commands.
7. **Replay with read-back.** Write one setting at a time from your own code, read it back, and power-cycle to check persistence. Start with lighting, which is harmless, before key slots.

### Gaps to close

| Gap | Why it matters | How to close |
| --- | --- | --- |
| Work-mode status commands and colours | Core of the LED integration | Step 6 |
| Addressability of the LED matrix beyond four channels | Decides whether per-session or progress displays are possible | Step 5, sweeping every lighting control in Studio |
| Whether key events arrive on the vendor channel | au05ctl reports none; vibekey-mac decodes key events there. The heartbeat may be what turns them on | Step 4, with and without heartbeat |
| Mouse-wheel binding format | Needed to restore factory knob behaviour from your own tool | Step 5 |
| Microphone format and gating | Sample rate, channels, and whether the mic streams only while the voice key is held | Steps 2 and 3 |
| Persistence of slot writes across power cycles | Decides between on-device and host-side remapping | Step 7 |

Firmware update and pairing stay with Ulanzi Studio. A new unit needs one Studio session to pair, and replaying firmware frames risks bricking the device.

## Software design

One user-level daemon, `agentallyd`, owns the dongle and exposes a local socket; everything else is a thin client. Only one process can reliably hold the vendor channel, so hooks and adapters never open the device themselves.

&#91;embedded content: agentallyd architecture · three clients, one daemon, one device\]

Clients reach the device only through the daemon's socket; the device layer is the only code that differs between Linux and macOS.

### Components

| Component | Responsibility | Linux | macOS |
| --- | --- | --- | --- |
| HID transport | Open vendor and input interfaces, hold them open, reconnect | hidapi over hidraw, udev rule for access | hidapi over IOKit, Input Monitoring permission |
| Frame codec | TEA, 64-byte frame build and parse, command table | Shared | Shared |
| Input grab | Stop factory keystrokes (Enter, Escape, PrintScreen, wheel) reaching apps when the daemon handles them | `EVIOCGRAB` on the dongle's evdev nodes | Seize the device through IOHIDManager |
| Key injection | Emit shortcuts and text | uinput (works on Wayland and X11) | CGEvent, Accessibility permission |
| Audio capture | Record from the dongle microphone on demand | PipeWire or ALSA | CoreAudio |
| Session registry | One record per agent session: source, id, directory, state, last change | Shared | Shared |
| LED policy | Reduce all session states to one light state | Shared | Shared |
| Action engine | Gestures (tap, double, hold), layers, profiles, bindings to actions | Shared | Shared |
| Local API | Commands in, events out | Unix socket in `$XDG_RUNTIME_DIR` | Unix socket in the user's temp directory |
| Service | Start at login, restart on failure | systemd user unit | launchd agent |

### Decisions

- **Language: Rust, building on halokey's protocol and HID crates if they hold up in Phase 0.** It is the only project aiming at both target platforms from one codebase, and its Linux path already runs. Fallback: a Python daemon on hidapi, porting au05ctl's codec, which is faster to write but harder to ship on macOS.
- **Host-side remapping, neutral device table.** Write a fixed set of unused codes (F13 to F18) into the six firmware slots once, then map them in the daemon. Profiles then switch instantly and never wear the device flash. Without the daemon running the keys do nothing harmful.
- **Socket protocol: JSON lines.** Requests such as `{"cmd":"session.update","source":"claude","id":"…","state":"waiting"}`; subscribers receive `key`, `knob`, `voice`, `battery` and `session` events. An `agentally` CLI wraps it so hooks are one short command.
- **Config: one TOML file** with device settings, profiles, bindings, LED policy and voice settings, reloaded on change.
- **Fail quiet.** If the daemon is down, hook commands exit 0 within 100 ms so they never slow or block Claude Code.

### LED policy

With several agents running, the lights show the most urgent state across all sessions. Revised in Phase 2 after capturing Studio: the firmware has no colour or state command, only off, solid or breathing per LED (light amber), so states differ by which LEDs are lit. Implemented mapping (full reference, hook mapping, timeouts and firmware behaviour in [docs/LIGHTS.md](LIGHTS.md)):

| Priority | State | Meaning | Key 1 (voice) | Key 2 (confirm) | Key 3 (cancel) | Knob |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | listening | Voice key held, recording (moved first in Phase 3: dictation usually happens while an agent waits) | solid (key 1's LED ignores host writes) | solid | solid | solid |
| 2 | waiting | An agent needs approval or an answer | off | breathe | breathe | breathe |
| 3 | error | A turn failed | off | off | solid | breathe |
| 4 | working | Tools running or model generating | off | off | off | breathe |
| 5 | done | Turn finished, unread | off | solid | off | solid |
| 6 | idle | Nothing active | off | off | off | solid, dims after the unit's work time |

## Integrations

### Claude Code

Claude Code hooks call `agentally session ...` with the session id and directory taken from the hook's JSON input. Event names below should be checked against the current hooks reference before wiring.

| Hook event | Session state sent |
| --- | --- |
| SessionStart | idle |
| UserPromptSubmit, PreToolUse, PostToolUse, PostToolUseFailure | working |
| PermissionRequest, Elicitation, Notification (permission or idle prompt) | waiting |
| Stop | done |
| StopFailure | error |
| SessionEnd | session removed |
| SubagentStart, SubagentStop | ignored (fired after Stop by background work) |

As implemented in Phase 2 (`agentally hook claude`); the full table is in [docs/LIGHTS.md](LIGHTS.md).

Default bindings for the coding profile (planned; the implemented defaults and every option are in [docs/CONFIG.md](CONFIG.md), all overridable in `~/.config/agentally/config.toml`):

| Control | Gesture | Action |
| --- | --- | --- |
| Voice key | Hold | Record while held; on release transcribe and insert at the prompt |
| Voice key | Double tap | Record hands-free until the next tap |
| Confirm | Tap | Enter (accept a permission prompt or submit) |
| Confirm | Hold | Submit the dictated text immediately (`voice_submit`, implemented) |
| Cancel | Tap | Escape (interrupt or reject) |
| Knob | Turn | Scroll; with the knob held, cycle through sessions that are waiting |
| Knob | Press | Jump to the most urgent session |

If Ulanzi Studio was ever installed on the Mac, remove its Claude Code and Codex hooks first so two tools do not fight over the lights.

### Voice input

1. Voice key down: the daemon sets the `listening` light and starts capturing from the dongle microphone.
2. Voice key up: audio goes to a speech-to-text backend. Two are supported from the start: whisper.cpp or faster-whisper in-process, and any OpenAI-compatible transcription endpoint on the local network.
3. Text is delivered by the active profile: bracketed paste through key injection for a plain terminal, or `orca terminal send` when the target is an Orca terminal.

Delivering text without pressing Enter is the default, so a misheard command is never submitted unseen.

As implemented in Phase 3 (details in [docs/VOICE.md](VOICE.md)): capture starts at key-down with `pw-record` so the 500 ms hold threshold does not clip the first word; the two backends are an OpenAI-compatible HTTP endpoint (default: a local whisper.cpp server, `packaging/linux/whisper-setup.sh`) and a per-recording command, rather than an in-process model; text is typed on the uinput keyboard (or handed to a command). A terminal enables bracketed paste only for its own clipboard paste, so key injection cannot produce it; Orca delivery is still open.

### Orca

Orca already tracks agent state as `working`, `waiting`, `blocked` and `done`, fed by hooks it installs into each agent's own settings while preserving user-added commands. The agentally hooks can therefore sit beside Orca's in Claude Code's settings.

- **State in:** the adapter polls `orca agent list --json` (and `orca terminal list --json` for handles) every 5 s, since each call costs about 0.3 s of CPU, and registers each agent as a session. This covers Codex and other agents with no hooks of their own. `blocked` maps to `waiting`.
- **Actions out:** `orca terminal send --terminal <handle>` delivers dictated text to the chosen agent; the knob selects the handle.
- **Deduplication:** a Claude Code session seen through both its hook and Orca is merged on its Orca terminal handle (hooks report `ORCA_TERMINAL_HANDLE`); the hook session wins.
- **Focus:** `orca terminal switch --terminal <handle>` brings a terminal forward; the knob uses it.
- **CLI path:** never run `orca` from PATH, which on GNOME is the screen reader; use `ORCA_CLI_COMMAND` from a hook, `orca.cli`, or Orca's Linux shim.

## Phased plan

Each phase ends with something that runs. Linux comes first because raw HID access, capture tooling and input grabbing are simplest there.

1. **Phase 0: verify (one or two evenings).** Pair the unit once in Ulanzi Studio. Run steps 1 to 4 of protocol discovery. Build halokey and run its CLI against your unit. *Exit:* merged `PROTOCOL.md`, descriptor dumps, decrypted fixture frames, and a go or no-go on reusing halokey's crates. *Status (2026-12-08):* done; go on halokey's codec crates, see `docs/PROTOCOL.md`.
2. **Phase 1: daemon core on Linux (one weekend).** Transport, codec, keepalive, heartbeat, battery, key and knob events, voice key from raw HID, udev rule, systemd user unit, socket API and `agentally monitor`. *Exit:* every control shows up as an event on the socket. *Status (2026-12-09):* done. The 24-hour connection test was dropped (decision 2026-12-09): on the ser9max port the receiver never disconnected (the one failed overnight run was the KVM's USB hub losing power), and day-to-day use shows disconnects in the journal (`receiver closed`) if they ever happen.
3. **Phase 2: lights and Claude Code (one weekend).** Capture Studio's status path (discovery steps 5 and 6), implement LED commands, session registry and LED policy, ship the hook snippet. *Exit:* the lights follow a live Claude Code session through working, waiting and done, with two sessions resolving by priority. *Status (2026-12-09):* done on the unit; `idle_prompt` notifications are ignored so a finished turn is not shown as waiting. Key 1's LED cannot be lit on its own from the host, only together with the other three in Always On mode (Studio capture and Linux test, 2026-12-09; see `docs/LIGHTS.md`).
4. **Phase 3: actions and voice (one weekend).** Input grab, uinput injection, gestures, TOML profiles, audio capture, both speech-to-text backends, paste delivery. *Exit:* hold the voice key, speak, and the text appears at the Claude Code prompt; confirm and cancel work on permission prompts. *Status (2026-12-09):* done on the unit with whisper.cpp small.en (about 1 s per 6 s of speech); delivery per gesture as typing, paste or Orca. Input grab and wake-press handling after the idle handoff tested the same day. Macros (text, a 1.5 s wait, Return on a bottom-key double tap) and a `voice.replace` rule tested on the unit the same day; a replace rule only fires on the words whisper actually writes, so pick rules from real mishearings.
5. **Phase 4: Orca adapter (a few evenings).** State polling, session merge, knob-driven terminal selection, `terminal send` delivery. *Exit:* with three agents in Orca, the knob reaches the waiting one and dictated text lands in its terminal. *Status (2026-12-09):* `terminal send` delivery done and tested; polling (`orca agent list` every 5 s, hook sessions win), session merge and knob tap `orca_next` tested on the unit (taps step through the agents while the pick is current; the first design's 8 s window was too short). Exit test passed on 2026-12-09: with this Claude Code session, a Codex terminal agent (no agentally hooks, seen only through polling) and a Syncthing session, the knob reached Codex and dictated text landed and was submitted in its terminal. Repeated on the review-fixed build (visited-agents rounds) the same day: four taps went here, Codex, Syncthing, here.
6. **Phase 5: macOS port (one to two weekends).** IOKit transport on hardware, device seize, CGEvent injection, CoreAudio capture, launchd agent, permission prompts, signing. *Exit:* Phases 1 to 4 exit tests pass on a Mac. *Status (2026-12-09):* works on a Mac mini (M1, macOS 27.2.1), tested on the unit: knob, paging, submit, push-to-talk and hands-free dictation (typed and into Orca), wake press kept off the desktop, browser profile, knob tap `orca_next`, lights from Claude Code hooks, Ulanzi Studio opened before and after agentallyd, and moving the receiver between the Mac and Ubuntu with a KVM switch. Not tried on the Mac: the Cancel key on a permission prompt, the knob double tap, more than two agents. Seizing the receiver needed no Input Monitoring permission. *2026-12-10:* installed on a MacBook Pro (macOS 26.7.3), all checks pass; there opening interface 2 was refused (0xE00002E2) until the permission was given and agentallyd restarted.
7. **Phase 6: harden and share.** Codec tests from fixtures, firmware version check with a refusal on unknown versions, sleep and resume handling, packaging, and upstream contributions for anything fixed in borrowed code. *Status (2026-12-09):* fixture tests decode every captured frame; LED writes refused on key-unit firmware other than 4.6.3 (`device.untested_firmware` overrides); clippy clean; CI workflow (tests, clippy `-D warnings`) ready for the public repo. Sleep and resume: a 30 s s2idle suspend (`rtcwake -m mem -s 30`) on 2026-12-09 kept the receiver enumerated and the daemon in vendor mode with no disconnect; keys, knob and breathing LEDs worked after waking. A longer sleep test was dropped: the ser9max runs 24x7 and never sleeps. A reboot the same day showed the daemon starting before logind granted access to `/dev/uinput`; it now retries in the background instead of at the next key press. Upstream: the firmware version offset fix was sent to halokey as jiangzhuo/halokey#20. Per-application profiles tested on the unit through `agentally focus` (the GNOME extension waits for a re-login).

## Risks and open questions

| Risk | Effect | Mitigation |
| --- | --- | --- |
| Firmware update changes the frame format or key | Control stops working; inputs still work as plain HID | Pin behaviour to known firmware versions (au05ctl tested 4.6.3), keep fixtures per version, refuse writes on unknown versions |
| LED matrix is not host-addressable | Status display limited to effects on four channels | Design the policy around six states that four channels can show; treat richer display as a bonus |
| Bad write to device memory | Wrong bindings, or worse | Back up the table before every write, read back, roll back on mismatch; never touch firmware frames |
| macOS permissions and signing | Input Monitoring and Accessibility prompts; unsigned builds are awkward | Ship as a signed app bundle hosting the daemon; document the two prompts (done 2026-12-09: Accessibility and Microphone; a certificate made on the Mac keeps them across updates) |
| Ulanzi Studio running at the same time | It takes the device's replies and re-pushes its own profile on connect | Detect Studio and stop with a clear message (done 2026-12-09 on macOS: a dialog, then agentallyd goes on once Studio has quit) |
| Wayland restrictions | No global focus tracking for per-app profiles | Use uinput for injection; a small GNOME Shell extension reports the focused app to agentallyd (done 2026-12-09), `agentally focus` for other desktops |
| Borrowed code is pre-alpha | Bugs in the foundation | Phase 0 go or no-go; the codec is small enough to rewrite from the notes |

### Legal note

Reverse engineering for interoperability with hardware you own is generally permitted in the US and EU, and the community tools reimplement the cipher without shipping vendor binaries. Keep it that way: publish protocol notes and your own code, do not redistribute Ulanzi Studio or its libraries, and state that the project is unaffiliated. The TEA key is embedded in vendor software; au05ctl publishes it as a protocol constant while one other project deliberately keeps it out of its repository, so decide which stance you want before making a repo public. This is not legal advice.

### Open questions

- [x] Does the microphone stream continuously or only while the voice key is held? Continuously; the key does not gate it (`docs/PROTOCOL.md`).
- [x] Which Work-mode commands does Studio send for each Claude Code event, and can colours be set? Only per-LED effect writes for keys 2, 3 and the knob, chosen by whether any session waits; no colour or state command exists (`docs/PROTOCOL.md`).
- [x] Do key events arrive on the vendor channel once the heartbeat is running? Yes, as `8b 10 <action> <state> <index>`, and the native reports stop.
- [ ] Do slot writes survive a power cycle? Still open; agentallyd reads the table and never writes it, so this matters only for a future on-device remapping feature.
- [x] Which Orca CLI command focuses a terminal? `orca terminal switch --terminal <handle>`.
- [ ] Does Orca expose its agent-status stream to outside subscribers, which would replace polling? Not found in the CLI; agentallyd polls `orca agent list` every 5 s.

## Sources

Pages opened for this plan, as of the date above: [Ulanzi product page](https://www.ulanzi.com/products/au05-vibe-key-ai-voice-input-keypad-i018), [halokey](https://github.com/jiangzhuo/halokey), [ulanzi-vibekey](https://github.com/kubja/ulanzi-vibekey), [au05ctl](https://github.com/kenwjj/au05ctl), [open-vibekey](https://github.com/coopjz/open-vibekey), [vibekey-elements](https://github.com/bemble/vibekey-elements), [Orca agent integrations and hooks](https://www.greptile.com/grepository/stablyai/orca/docs/agent-integrations-and-hooks).

Known only from search summaries, not opened: [vibekey-linux](https://github.com/henrycondon/vibekey-linux), [vibekey-driver](https://github.com/jimmibram/vibekey-driver), [vibekey-mac](https://github.com/juansebsol/openvibe-vibekey-mac), [vibekey PR 1](https://github.com/ehurrn/vibekey/pull/1), [Orca CLI reference](https://onorca.dev/docs/cli/reference), [Orca CLI skill](https://mcpservers.org/tr/agent-skills/stablyai/orca-cli). The protocol documents inside the repositories could not be fetched and are the first reading in Phase 0. Claude Code hook event names are from general knowledge, not a page opened here.
