# Configuring agentally: a guide for coding agents

The user wants help with agentally. It drives the Ulanzi Vibekey AU05 keypad (three
keys, a knob, four LEDs, a microphone): the LEDs show the state of the
user's coding agents, the keys and knob act on them, and the top key
dictates. agentallyd is the daemon; `agentally` is its command line.
This computer's current setup is at the end.

If the user has not said what they want yet: in a few lines, tell them
what they can change (below) and how it is set up now, then ask.

## Rules

- Everything is in one TOML file (path below). Write only what changes:
  anything left out keeps the built-in default. Edit the file in place and
  keep the user's own lines and comments. If a table such as
  `[lights.working]` is already in the file, change it there; never add a
  second one. Older files may say vibekey, agentally's name before 0.3.0.
- Do not copy the whole default file into it, and do not run
  `agentally config init` (it does that): later changes to the defaults
  would no longer reach the user.
- agentallyd applies a saved change within a second. Never restart it for a
  config change.
- A file with a mistake is not applied; the previous config stays in effect.
  So after every edit run `agentally config check --json` and fix what it
  reports until `ok` and `applied` are both true. If `ok` is true but
  `applied` is not, its `note` says why (agentallyd not running, or reading
  another file): tell the user.
- Look up exact names and values in `agentally config defaults` (every
  setting with comments) rather than guessing. `agentally config show`
  prints the effective config.
- Tell the user about side effects: binding `double` on a control delays
  its `tap` by `gestures.double_tap_ms` (300 ms by default).
- Ask the user first before you: change the settings stored on the keypad
  (`agentally device set`), add or remove agent hooks (`agentally hooks`),
  run anything with sudo, or point voice input at a cloud service. Never
  write an API key into the file: `voice.stt.api_key_env` names an
  environment variable instead.
- If something does not work (rather than needs changing), `agentally fix
  --guide` is the guide for that.
- `agentally fix-lights` asks the user questions: tell them to run it
  themselves. Leave the keypad's own key table alone (agentally never
  writes it).

## Check your work

1. `agentally config check --json`: `ok` (the file is valid), `applied`
   (the running agentallyd uses it), `error` (with the setting's name).
2. Lights: `agentally session waiting` shows that state's pattern on the
   keypad until `agentally session end` (states: waiting, error,
   listening, working, done, idle). Ask the user what they see.
3. Keys: `timeout 20 agentally monitor` prints each press, gesture and
   knob step while the user tries them. It never exits on its own, so
   always give it a timeout.

## The keypad

- Controls: `key1` (top; voice by default), `key2` (middle; confirm and
  submit), `key3` (bottom; Escape), `knob` (press and turn).
- Gestures: `tap`, `double`, `hold` on every control; `left`, `right`,
  `press_left`, `press_right` on the knob.
- LEDs: `key1`, `key2`, `key3`, `knob`; each `off`, `solid` or `breathe`.
  Key 1's LED cannot be lit by agentally, so a pattern must differ in the
  other three.
- Agent states, most urgent first (the LEDs show the most urgent across
  all sessions): listening, waiting, error, working, done, idle.

## Other devices

Each device has its own layout; the AU05's are the plain `[bindings.*]`,
`[lights.*]`, `voice.cancel` and `[profiles.<name>.bindings.*]` (the same as
`[devices.au05.*]`; never set one thing both ways). The Apple TV Siri Remote
(`siri_remote`) has controls `select`, `up`, `down`, `left`, `right`, `back`,
`tv`, `play_pause`, `siri`, `volume_up`, `volume_down`, `mute`, `power`, no
lights, and only the same gestures (nothing turns). It is driven on Linux and
macOS: set it up with `agentally device setup siri_remote`; its layout is
`[devices.siri_remote.*]`. The SikaiCase PicoKey (`picokey`) has keys
`talk`, `yes`, `no` and a `knob` that presses and turns like the AU05's, no
lights, and is driven on Linux and macOS, by cable or through the wireless
one's receiver (`agentally device setup picokey`); its layout is
`[devices.picokey.*]`. Which
device is driven: `agentally device list`, `agentally device use <id|auto>`.

    [devices.siri_remote]
    voice_cancel = "back"

    [devices.siri_remote.bindings.back]
    tap = "Escape"

    [profiles.browser]
    match = ["firefox"]
    [profiles.browser.devices.siri_remote.bindings.up]
    tap = "PageUp"

## Recipes

Examples of the syntax, not the defaults (`agentally config defaults` has
those). Key and modifier names are not case-sensitive.

Bind a shortcut, text, a command, the wheel or a macro:

    [bindings.key3]
    tap = "ctrl+c"                       # a shortcut; on macOS cmd = super
    double = { text = "yes\n" }          # typed text, US layout, ASCII only
    hold = { command = "notify-send hi" }

    [bindings.knob]
    left = { scroll = 3 }                # positive scrolls up
    right = { scroll = -3 }

    [macros]
    clear = ["Ctrl+U", { text = "/clear" }, "Return"]
    [bindings.key2]
    double = { macro = "clear" }

Other actions: `"none"`, `"ack"`, `"voice"` (hold: push-to-talk),
`"voice_toggle"` (hands-free), `"voice_submit"`, `"voice_deliver_toggle"`,
`"orca_next"`, `{ keys = [...] }`, `{ hold = "F13" }`. A binding replaces
the default for that gesture only.

Bindings for one application, while it has the focus. A profile replaces
only the gestures it lists; everything else keeps the usual bindings, so a
change to `[bindings]` applies in every profile that does not list that
gesture. `agentally status` shows the focused application's name on its
`bindings` line:

    [profiles.browser]
    match = ["google-chrome", "firefox"]
    [profiles.browser.bindings.knob]
    left = "Ctrl+Shift+Tab"
    right = "Ctrl+Tab"

Lights for a state. Brightness 0 to 20: the keypad's own is 7, and 2 is the
dimmest seen to light the knob (0 may leave it dark), so change it a step or
two at a time and preview it. Speed 1 (slow) to 6 (fast). `steady = false`
lets lit LEDs fade after a few seconds:

    [lights.working]
    brightness = 3
    [lights.waiting]
    brightness = 20
    knob = "solid"

Voice input (`[voice]`): `language` ("en", "de", "auto"), `prompt` (names
and jargon to recognise), `[voice.replace]` (fix words the model keeps
getting wrong), `deliver` ("type", "orca" or "command"), `submit` (press
Return after the text). The speech-to-text service is `[voice.stt]`; the
default is a local server that `agentally setup` installs. Its model is not
in the config file: `agentally setup --model base.en` switches to a smaller,
faster one (142 MB in memory instead of about 500 for the default
`small.en`), `--model large-v3-turbo` to a more accurate one; a model
without `.en` in its name understands other languages (then set
`language`). Setup downloads the model; ask first, as with the hooks.

Timing: `[gestures]` hold_ms and double_tap_ms; `[sessions]` done_decay_s;
`[device]` idle_handoff_s (hand the keys back to the keypad after this
long idle).

The model a coding agent runs with when agentally opens it (Configure,
Fix); any name the agent's `--model` takes, "" for its own default:

    [coding_agents.configure]
    claude = "sonnet"
    pi = "area51/qwen3.8-flash-next"     # pi: provider/id

    [coding_agents.fix]                  # unset: the configure model
    claude = "opus"

Another agent's hooks: `agentally hooks install <agent>` (claude, codex,
pi, gemini, qwen, droid, copilot, opencode); `[hooks.<agent>]` maps its
events to states.

## On the keypad, not in the file

`agentally device` shows the settings stored on the keypad itself, which
go with it to other computers; `agentally device set <setting> <value>`
changes one (ask first): `brightness` 0 to 20, `lights` active/on/off,
`standby` and `sleep` delays, `noise-reduction` on/off.

## When something does not work

`agentally status` (daemon, keypad, config error, focused application),
`agentally check` (installation, permissions, hooks, voice),
`agentally sessions` (agents it knows about), `agentally hooks status`.
More: docs/CONFIG.md, docs/LIGHTS.md and docs/VOICE.md at
https://github.com/jacob-huang/agentally.
