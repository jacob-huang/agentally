# Configuration

Everything the unit does is set in one TOML file: what each key, gesture and
knob turn does, the LED pattern for each agent state, how agent hook events
map to states, and the timings. agentally works without the file: the built-in
defaults apply.

The easiest way is to ask your coding agent:

    Run `agentally config guide` and help me set up my Ulanzi Vibekey AU05 keypad.

| Command | What it does |
| --- | --- |
| `agentally config guide` | How to configure agentally, written for coding agents (rules, checks, recipes), with this computer's setup and your current settings |
| `agentally config agent` | Open your coding agent in a terminal, asked to help you configure agentally (**Configure with …** in the menus): the one you chose (`--choose NAME`, or **Coding agent** in the menus), else the one you used last, else the first installed; `--fix` (or `agentally fix`) asks it to fix what keeps your file from applying; `--list` shows the agents found |
| `agentally config summary` | The settings in effect, in words: what each key and knob gesture does, per-application profiles, lights, voice and timing; your own settings are marked "(yours)" (`--window`: in a new terminal, as **Show settings…** in the menus does) |
| `agentally config edit` | Open the file in the desktop's text editor, creating it with only comments if there is none |
| `agentally config path` | Where the file lives: `$XDG_CONFIG_HOME/agentally/config.toml` (default `~/.config/agentally/`) |
| `agentally config init` | Write the commented defaults there to start from (`--force` overwrites, keeping `config.toml.bak`) |
| `agentally config check` | Validate your file without touching the daemon; `--json` also says whether the running agentallyd applied it, and exits 1 if the file is invalid |
| `agentally config show` | Print the effective config: defaults plus your file |
| `agentally config defaults` | Print the commented built-in defaults |

The full reference is the commented default file,
[`crates/agentally-config/default.toml`](../crates/agentally-config/default.toml)
(`agentally config defaults`). This page summarises it.

## How the file is applied

- **Your file overrides the defaults line by line.** A file containing only

      [bindings.key1]
      hold = { hold = "F13", listening = true }

  changes that one binding and keeps every other default. A binding is
  replaced whole: setting `{ command = … }` drops a default `{ hold = … }`.
  If you start from `agentally config init`, every value is in your file, so
  later changes to the built-in defaults will not reach you.
- **Live reload.** agentallyd checks the file every second and applies a change
  at once: bindings, gestures, LED patterns, hook mapping, session timeouts
  and the idle handoff. Deleting the file goes back to the defaults.
- **Mistakes never break the device.** An invalid file is reported in
  `agentally status` (`config ERROR, previous config in effect: …`), in the
  top-bar, tray and menu-bar menus (`Config not applied: …`) and the
  journal, with the location (`bindings.key2.tap: unknown modifier "ctlr"`),
  and the last good config stays in effect. At startup a broken file means
  built-in defaults. Unknown sections or keys are errors, so typos show up.
- `agentallyd --config PATH` uses another file. `--idle-handoff SECONDS` on the
  command line overrides `device.idle_handoff_s`.

## Bindings here, not on the device

The unit also stores a key table of its own: one key or combination (up to
four keys) per control, typed by the firmware whenever agentallyd is not
driving the keys. It has no taps, holds or macros; those are host-side, in
this file (olanzi works the same way). agentallyd identifies each control by
its physical position, never by what the table holds, so your bindings work
whatever the table says. It reads the table but never writes it:

    agentally keys              # what each control types without agentallyd
    agentally keys --refresh    # read it again (Ulanzi Studio may change it)

The table still matters in three places:

- **agentallyd not running:** the table is the fallback.
- **Idle handoff:** after `device.idle_handoff_s` the keys go back to the
  firmware so the key unit can sleep. agentallyd holds the unit's input
  devices exclusively, so the press that wakes it is not typed on the
  desktop (on Linux this needs the udev rule; see `agentally status`: `input devices
  held`). If the table gives that control a binding no other control
  shares, the wake press also counts as a gesture: holding the top key
  after an idle period starts dictation. Controls bound alike (the
  `ErrorRollOver` code on several controls) can only wake the unit; press
  again.
- **Before agentallyd connects:** a moment at plug-in.

## Controls and gestures

| Control | Gestures |
| --- | --- |
| `key1` (top, voice) | `tap`, `double`, `hold` |
| `key2` (middle, confirm) | `tap`, `double`, `hold` |
| `key3` (bottom, cancel) | `tap`, `double`, `hold` |
| `knob` | `tap` (press), `double`, `hold`, `left`, `right`, `press_left`, `press_right` |

Timing (`[gestures]`): `hold_ms` (default 500), `double_tap_ms` (300),
`debounce_ms` (30).

- A tap fires on release. If `double` is bound on that control, a tap waits
  `double_tap_ms` for a second press first, so leave `double` unbound where
  you want instant taps.
- If `hold` is bound, a press held for `hold_ms` fires `hold` while still down
  and is not a tap. If `hold` is unbound, a long press is just a tap.
- Turning the knob while pressed gives `press_left` / `press_right`; that
  press then is neither a tap nor a hold.
- Every gesture is published on the socket as
  `{"kind":"gesture","control":"key2","gesture":"tap"}`, bound or not, so other
  programs can react to the unit (`agentally monitor` shows them).

## Actions

| Action | Meaning |
| --- | --- |
| `"none"` | Nothing (the gesture is still published) |
| `"ack"` | Mark finished agent turns as seen (`done` → idle) |
| `"voice"` | On `hold` only: push-to-talk. Record while held, type the transcript on release ([VOICE.md](VOICE.md)) |
| `"voice_toggle"` | On `tap` or `double`: hands-free. Record until the next press of the same key |
| `{ voice = "hold", deliver = "orca" }` | Push-to-talk with its own delivery (`"type"`, `"orca"` or `"command"`) |
| `{ voice = "toggle", deliver = "type" }` | Hands-free with its own delivery |
| `"voice_deliver_toggle"` | Switch dictation between typing and Orca until agentallyd restarts; a desktop notification says which |
| `"orca_next"` | Show the most urgent agent's Orca terminal; pressed again while that pick is current (`orca.select_s`), the next one, unless a more urgent agent has turned up since. The agent shown becomes the Orca dictation target for `orca.select_s`. A notification names it (`project: waiting (1/3)`) |
| `"voice_submit"` | Submit dictation: finish a running recording and press Return after its text, or press Return after the text still being transcribed, or Enter in the Orca terminal that got a dictation in the last 30 s; otherwise just Return |
| `"Return"`, `"ctrl+shift+t"` | Press a key or shortcut |
| `{ keys = ["Down", "Return"] }` | Several shortcuts in a row |
| `{ macro = "name" }` | Run a macro from `[macros]` (below) |
| `{ macro = ["Ctrl+L", { wait_ms = 300 }, { text = "hi" }] }` | An inline macro |
| `{ text = "yes\n" }` | Type text (US layout, ASCII; `\n` is Enter) |
| `{ command = "notify-send hi" }` | Run `sh -c` with `AGENTALLY_CONTROL` and `AGENTALLY_GESTURE` set; output discarded |
| `{ scroll = 3 }` | Mouse wheel; positive scrolls up |
| `{ hold = "F13" }` | On `hold` only: keep the shortcut down until the key is released |
| `{ hold = "F13", listening = true }` | Same, and show the `listening` LEDs meanwhile (push-to-talk) |

Key names: `a`–`z`, `0`–`9`, `F1`–`F24`, `Return` (`Enter`), `Escape` (`Esc`),
`Tab`, `space`, `BackSpace`, `Delete`, `Insert`, `Home`, `End`, `PageUp`,
`PageDown`, `Up`, `Down`, `Left`, `Right`, `minus`, `equal`, `bracketleft`,
`bracketright`, `backslash`, `semicolon`, `apostrophe`, `grave`, `comma`,
`period`, `slash`, `CapsLock`, `Print`, `Pause`, `Menu`, `VolumeUp`,
`VolumeDown`, `Mute`, `MicMute`, `PlayPause`, `Next`, `Previous`, `Stop`. On macOS the volume, mute and media keys are sent as media keys,
so modifiers bound with them are ignored.
Modifiers: `ctrl`, `shift`, `alt`, `altgr`, `super` (also `meta`, `win`,
`cmd`). Names are case-insensitive.

On Linux, keys, text and scrolling go to the focused window through a virtual keyboard
on `/dev/uinput`, which works on Wayland and X11. That needs the uinput line
of `packaging/linux/70-agentally.rules`; without it, `agentally status` shows
`key actions disabled` and commands, `ack` and socket events still work.

On macOS they are posted as system events, which needs the Accessibility
permission (macOS 27: Device Control and Data Access). `super` (`cmd`) is
Command and `alt` is Option; shortcuts are not translated, so write `Cmd+C`
where Linux has `Ctrl+C`.

While agentallyd runs, the unit's own key table is not used: the keys type
nothing except what is bound here. When the daemon hands the keys back to the
firmware (idle, or stopped), the firmware's table applies again.

## Macros

A macro is a list of steps run in order. Name it under `[macros]` to reuse
it on several controls, or write it inline in a binding.

    [macros]
    clear_and_ask = ["Ctrl+U", { text = "/clear" }, "Return", { wait_ms = 500 }, { text = "status?" }, "Return"]

    [bindings.key3]
    double = { macro = "clear_and_ask" }

| Step | Does |
| --- | --- |
| `"Ctrl+L"` | Press a shortcut |
| `{ keys = ["End", "Return"] }` | Several shortcuts |
| `{ text = "hello" }` | Type text (US layout, ASCII) |
| `{ command = "notify-send hi" }` | Start a command (`sh -c`); the macro does not wait for it |
| `{ wait_ms = 300 }` | Pause, 1-10000 ms |

At most 64 steps and 10 s of waits per macro: actions run one at a time,
so a long macro delays the next key press. On knob turns every detent runs
the whole macro and they queue, so keep waits out of macros bound there.
Macros cannot contain voice or
other macros. The step list is olanzi's macro model without app switching
(use a `command` step, e.g. `wmctrl -a Firefox`).

## Default bindings

Set up for Claude Code in a terminal:

| Control | Gesture | Action | Why |
| --- | --- | --- | --- |
| key1 | hold | `voice` | Push-to-talk: speak while holding, the text is typed on release |
| key1 | double | `voice_toggle` | Hands-free dictation until the next press of key1 |
| key1 | tap | none | Free (a bound `double` delays it by `double_tap_ms`) |
| key2 | tap, hold | `voice_submit` | Confirm: Return (accept a permission prompt or submit); during dictation, finish it and send it once the text is in |
| key3 | tap | `Escape` | Cancel: interrupt or reject |
| knob | left / right | `Up` / `Down` | Move through menu options and prompt history |
| knob | press_left / press_right | `PageUp` / `PageDown` | Faster scrolling |
| knob | tap | `orca_next` | Show the most urgent agent's Orca terminal; tap again for the next |
| knob | double | `voice_deliver_toggle` | Switch dictation between typing at the cursor and Orca |
| knob | hold | none | Free |

In a permission prompt: turn the knob to pick an option, press the middle key
to accept, the bottom key to reject. Any key press also marks finished turns
as seen (`sessions.ack_on_any_key`).

## LED patterns

`[lights.<state>]` for each of `waiting`, `error`, `listening`, `working`,
`done`, `idle`: `key1`, `key2`, `key3`, `knob` = `"off"`, `"solid"` or
`"breathe"`, and `steady` = keep lit LEDs on (true) or let them dim after the
unit's work time (false). Optional `brightness` = 0 to 20 for that state,
e.g. a dim knob while working and full brightness while an agent waits:

    [lights.working]
    brightness = 3
    [lights.waiting]
    brightness = 20

States without one use the keypad's own brightness (`agentally device set
brightness`), which agentallyd also puts back when it stops. With no
`brightness` anywhere it leaves brightness alone.

Optional `speed` = 1 (slowest) to 6 (fastest) sets how fast breathing LEDs
breathe in that state, e.g. a slow knob while working and a quick pulse
while an agent waits:

    [lights.working]
    speed = 2
    [lights.waiting]
    speed = 6

One breath takes 4.3 s at speed 1, 3.3 s at 2, 2.3 s at 3, 1.3 s at 4 (the
keypad's own), 0.7 s at 5 and 0.5 s at 6. States without one use the
keypad's own speed, which agentallyd also puts back when it stops; with no
`speed` anywhere it leaves speed alone. Patterns, priorities and firmware behaviour are in
[LIGHTS.md](LIGHTS.md). `device.drive_lights = false` stops agentallyd from
touching the LEDs and puts your own settings back.

## Agent hooks

`[hooks.<agent>]` maps event names to a state, `"end"` (forget the session),
`"settle"` (a working session becomes idle, other states stay: for "the
agent is at rest" signals that also follow a turn you interrupted, which
sends no stop event) or `"ignore"`. `"Event:detail"` entries match a subtype
first (Claude Code's `notification_type`). Unlisted events are ignored.
`agentally hook <agent>` reads the hook's JSON on stdin (`hook_event_name`,
`session_id` or `sessionId`, `cwd`, and as the detail `notification_type`,
`detail` or Copilot's `recoverable`) and sends it to the daemon, which
applies the table, so a config change takes effect without reinstalling
hooks. For an agent that does not put the event name in its JSON, pass
`--event NAME`.

The defaults cover the agents `agentally hooks install` knows:

| Agent | `hooks install` writes | Notes |
| --- | --- | --- |
| `claude` | `~/.claude/settings.json` | |
| `codex` | `$CODEX_HOME/hooks.json` | trust them once with `/hooks` in Codex |
| `pi` | `~/.pi/agent/extensions/agentally.ts` | an extension; `/reload` in pi |
| `gemini` | `~/.gemini/settings.json` | no error event; a turn you interrupt shows working until the next |
| `qwen` | `~/.qwen/settings.json` | Claude Code's events; a turn you interrupt shows working until the next |
| `droid` | `~/.factory/hooks.json` | a turn you stop shows idle a minute later |
| `copilot` | `~/.copilot/hooks/agentally.json` | a file of its own |
| `opencode` | `~/.config/opencode/plugins/agentally.js` | a plugin; needs opencode 1.18.29 or later (older ones would not start with it, so install refuses) |

opencode 2 runs plugins in a background service that its terminals share:
a session stays listed (idle) after you close its terminal, until the
service stops, and the tray cannot bring it to the front (Orca still can).

Example for another agent:

    [hooks.myagent]
    start = "working"
    needs_input = "waiting"
    finished = "done"
    exit = "end"

with its hook running `agentally hook myagent --event finished` and so on.

## Voice input

`[voice]` and `[voice.stt]` choose the microphone, the speech-to-text service
and where the text goes. Setup and troubleshooting are in
[VOICE.md](VOICE.md).

| Key | Default | Meaning |
| --- | --- | --- |
| `voice.source` | `"auto"` | Microphone: a PipeWire node, or on macOS part of an input device's name; `auto` is the AU05's microphone while it is the active device, else the default input |
| `voice.capture` | `""` | Custom capture command instead of the built-in capture (`pw-record` on Linux): raw s16le mono 16 kHz on stdout until killed |
| `voice.cancel` | `"key3"` | Pressing this while recording discards the recording (and does nothing else); `"none"` disables |
| `voice.max_s` | 120 | Recording stops by itself after this long |
| `voice.min_ms` | 400 | Shorter recordings are dropped |
| `voice.silence_dbfs` | -55.0 | Recordings quieter than this (RMS) are not sent |
| `voice.normalize` | true | Raise quiet recordings (by up to 30 dB) before sending |
| `voice.language` | `"en"` | Spoken language, or `"auto"` |
| `voice.prompt` | jargon list | Words to bias recognition towards |
| `voice.timeout_s` | 60 | How long to wait for the service |
| `voice.deliver` | `"type"` | `"type"` on the virtual keyboard, `"orca"` (send to the agent's Orca terminal, see [VOICE.md](VOICE.md#orca)) or `"command"` |
| `voice.orca_cli` | `""` | Path of the `orca` CLI for `deliver = "orca"`; empty uses the one the hook reported |
| `voice.deliver_command` | `""` | With `deliver = "command"`: `sh -c`, text on stdin and in `AGENTALLY_TEXT` |
| `voice.trailing_space` | true | Add a space after the text |
| `voice.submit` | false | Press Return after typing |
| `[voice.replace]` | empty | Fixes applied to every transcript: `"vibe key d" = "agentallyd"`. Whole words or phrases, any letter case, longest first. Matches the transcript as written, so copy the wrong words from a real transcript (`journalctl --user -u agentallyd` does not log text; check what landed) |
| `voice.stt.backend` | `"http"` | `"http"` (OpenAI-compatible) or `"command"` |
| `voice.stt.url` | `http://127.0.0.1:8178/v1/audio/transcriptions` | Endpoint; the default is the local whisper.cpp server that `agentally setup` starts |
| `voice.stt.model` | `"whisper-1"` | Sent as the `model` field |
| `voice.stt.api_key_env` | `""` | Environment variable holding a bearer token |
| `voice.stt.command` | `""` | With `backend = "command"`: `sh -c`, WAV path in `AGENTALLY_WAV`, transcript on stdout |

## Sessions and device

| Key | Default | Meaning |
| --- | --- | --- |
| `sessions.done_decay_s` | 600 | `done` fades to idle after this long |
| `sessions.working_stale_s` | 1800 | `working` with no update counts as idle after this long |
| `sessions.forget_s` | 43200 | Sessions with no update are forgotten |
| `sessions.ack_on_any_key` | true | Any key press marks finished turns as seen |
| `device.idle_handoff_s` | 300 | Hand the keys back to the firmware after this long without input and with no active agent; 0 = never |
| `device.drive_lights` | true | Drive the LEDs from agent state |
| `device.untested_firmware` | false | Write the LEDs, and allow `agentally device set`, even when the key unit reports firmware other than the tested 4.6.3. Off, the LEDs are left alone there (logged once; `agentally status` marks the firmware untested); keys and voice work either way |

## Orca

agentallyd reads agent states from Orca
with `orca agent list`, so agents that do not report through agentally
hooks (Codex without `agentally hooks install codex`, Orca chats) drive the lights too. An agent whose terminal a
hook session already reports on is skipped. A turn that finished before
agentallyd first saw it is not shown; such a terminal is still reachable
with `orca_next`. `agentally sessions` lists polled agents as `<agent>/orca`
(e.g. `codex/orca`).

| Key | Default | Meaning |
| --- | --- | --- |
| `orca.poll_s` | 5 | Seconds between polls; each runs the Orca CLI (about 0.3 s of CPU). 0 = off |
| `orca.cli` | `""` | Orca CLI path; empty = `voice.orca_cli`, else the path hooks report (`ORCA_CLI_COMMAND`), else `~/.config/orca/linux-orca-cli-shim/orca` (macOS: the one inside `Orca.app`). Never `orca` on PATH: on GNOME that is the Orca screen reader |
| `orca.select_s` | 300 | How long an agent picked with `orca_next` stays the dictation target |

When Orca is not running the poll fails; agentallyd logs it once and tries
again every 30 s.

## Updates

| Key | Default | Meaning |
| --- | --- | --- |
| `updates.check` | true | Look for a new release on GitHub and ask whether to install it |
| `updates.every_h` | 24 | Hours between looks; the first is a minute after agentallyd starts |

You are asked at most once a day, and not again about a version you skip.
Nothing is installed without your answer. `agentally status` shows a waiting
update, `agentally update` installs it.

## Coding agents

The model each coding agent runs with when agentally opens it. Any name
the agent's `--model` takes; `""` (the default) leaves the agent's own
choice. Agents: `claude`, `codex`, `pi`, `gemini`, `qwen`.

| Table | Used by |
| --- | --- |
| `coding_agents.configure` | **Configure with …**, `agentally config agent`, setup's offer to make the keys yours |
| `coding_agents.fix` | **Fix with …**, `agentally fix`, `config agent --fix`; unset: the configure model |

    [coding_agents.configure]
    claude = "sonnet"                    # sonnet, opus, haiku or a full id
    pi = "area51/qwen3.8-flash-next"     # pi: provider/id

    [coding_agents.fix]
    claude = "opus"                      # finding a cause pays off a stronger model

A mistake elsewhere in the file does not cost the fix model: `agentally fix`
reads only this table.

## Devices

agentally drives one device at a time: the Ulanzi Vibekey AU05 keypad (`au05`),
the Apple TV Siri Remote (`siri_remote`; set it up with
`agentally device setup siri_remote`) and the SikaiCase PicoKey (`picokey`;
`agentally device setup picokey`). `agentally device list`
shows them and `agentally device use <id|auto>` chooses; automatic (the
default) uses the device that is attached, the one used last if several.

Each device has its own layout, with the same gestures and actions as
above:

    [devices.siri_remote]
    voice_cancel = "back"                # the control that throws a recording away

    [devices.siri_remote.bindings.select]
    tap = "voice_submit"

    [devices.siri_remote.bindings.play_pause]
    tap = "orca_next"
    double = "voice_deliver_toggle"

    [devices.au05.lights.waiting]        # devices with lights only
    key2 = "breathe"

- The controls are the device's own (`agentally config defaults` lists the
  Apple TV Siri Remote's: `select`, `up`, `down`, `left`, `right`, `back`, `tv`,
  `play_pause`, `siri`, `volume_up`, `volume_down`, `mute`, `power`; the
  SikaiCase PicoKey's: `talk`, `yes`, `no`, `knob`), and only knobs turn. The
  PicoKey's knob does not press, so `tap`, `double`, `hold`, `press_left`
  and `press_right` on it never fire.
- The tables this page describes without `devices.` (`[bindings.*]`,
  `[lights.*]`, `voice.cancel`, `[profiles.<name>.bindings.*]`) are the
  AU05's and keep working. They are the same as `[devices.au05.*]`
  (`voice_cancel`, `profiles.<name>.devices.au05.bindings.*`); set one
  AU05 table in both forms and the file is an error. `[device]` stays where
  it is (the AU05's hardware settings) and is not part of the per-device
  layout.
- Profiles take a device too: `[profiles.browser.devices.siri_remote.bindings.up]`.
- `voice.source = "auto"` follows the device (see [VOICE.md](VOICE.md)).
- Nothing changes for an AU05 alone: no file needs editing.

## Per-application profiles

A profile changes some bindings while a given application has the focus:

    [profiles.browser]
    match = ["firefox", "org.mozilla.firefox", "google-chrome"]
    [profiles.browser.bindings.knob]
    left = "Ctrl+Shift+Tab"
    right = "Ctrl+Tab"

    [profiles.terminal]
    match = ["org.gnome.Ptyxis", "kitty"]
    [profiles.terminal.bindings.key3]
    double = "Ctrl+C"

- **Overrides, not replacements.** A profile's bindings are laid over
  `[bindings]`; every gesture it leaves out keeps its usual binding.
  Bindings take the same values as in `[bindings]`, macros included.
- **Matching.** `match` lists application ids or window classes; letter case
  and a trailing `.desktop` are ignored. Profiles are tried in name order and
  the first match wins. No match: the usual bindings.
- **Who reports the focus.** On GNOME, the extension in
  `packaging/gnome-shell/` (enabled by `agentally setup`,
  then log out and back in once). It sends the window class, application id
  and sandboxed app id of the focused window, never its title, to
  agentallyd's socket, and re-sends it every minute so a restarted daemon
  catches up. On other desktops call `agentally focus <app> [--name <other>]`
  from a window-manager hook; `agentally focus` alone means no application.
  On macOS agentallyd looks itself, once a second and only if there are
  profiles; the names are the bundle id (`com.google.Chrome`) and the
  application's name.
- **Finding the names.** `agentally status` shows the focused application
  (`bindings ... (focus: firefox)`), and `agentally monitor` prints each change.
  The extra names (application id and so on) are matched too; the window
  class is the one shown.

## Not configurable yet

- Layers (olanzi-style momentary layers), and profiles chosen by anything
  other than the focused application (per-application profiles: above).
- App-switch macro steps that wait until the app is in front, and
  olanzi's QMK-style macro text form.
- Repeat counts (olanzi's "burst" output).
