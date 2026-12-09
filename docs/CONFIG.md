# Configuration

Everything the unit does is set in one TOML file: what each key, gesture and
knob turn does, the LED pattern for each agent state, how agent hook events
map to states, and the timings. vibekey works without the file: the built-in
defaults apply.

| Command | What it does |
| --- | --- |
| `vibekey config path` | Where the file lives: `$XDG_CONFIG_HOME/vibekey/config.toml` (default `~/.config/vibekey/`) |
| `vibekey config init` | Write the commented defaults there to start from (`--force` overwrites, keeping `config.toml.bak`) |
| `vibekey config check` | Validate your file without touching the daemon |
| `vibekey config show` | Print the effective config: defaults plus your file |
| `vibekey config defaults` | Print the commented built-in defaults |

The full reference is the commented default file,
[`crates/vibekey-config/default.toml`](../crates/vibekey-config/default.toml)
(`vibekey config defaults`). This page summarises it.

## How the file is applied

- **Your file overrides the defaults line by line.** A file containing only

      [bindings.key1]
      hold = { hold = "F13", listening = true }

  changes that one binding and keeps every other default. A binding is
  replaced whole: setting `{ command = … }` drops a default `{ hold = … }`.
  If you start from `vibekey config init`, every value is in your file, so
  later changes to the built-in defaults will not reach you.
- **Live reload.** vibekeyd checks the file every second and applies a change
  at once: bindings, gestures, LED patterns, hook mapping, session timeouts
  and the idle handoff. Deleting the file goes back to the defaults.
- **Mistakes never break the device.** An invalid file is reported in
  `vibekey status` (`config ERROR, previous config in effect: …`) and the
  journal, with the location (`bindings.key2.tap: unknown modifier "ctlr"`),
  and the last good config stays in effect. At startup a broken file means
  built-in defaults. Unknown sections or keys are errors, so typos show up.
- `vibekeyd --config PATH` uses another file. `--idle-handoff SECONDS` on the
  command line overrides `device.idle_handoff_s`.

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
  programs can react to the unit (`vibekey monitor` shows them).

## Actions

| Action | Meaning |
| --- | --- |
| `"none"` | Nothing (the gesture is still published) |
| `"ack"` | Mark finished agent turns as seen (`done` → idle) |
| `"Return"`, `"ctrl+shift+t"` | Press a key or shortcut |
| `{ keys = ["Down", "Return"] }` | Several shortcuts in a row |
| `{ text = "yes\n" }` | Type text (US layout, ASCII; `\n` is Enter) |
| `{ command = "notify-send hi" }` | Run `sh -c` with `VIBEKEY_CONTROL` and `VIBEKEY_GESTURE` set; output discarded |
| `{ scroll = 3 }` | Mouse wheel; positive scrolls up |
| `{ hold = "F13" }` | On `hold` only: keep the shortcut down until the key is released |
| `{ hold = "F13", listening = true }` | Same, and show the `listening` LEDs meanwhile (push-to-talk) |

Key names: `a`–`z`, `0`–`9`, `F1`–`F24`, `Return` (`Enter`), `Escape` (`Esc`),
`Tab`, `space`, `BackSpace`, `Delete`, `Insert`, `Home`, `End`, `PageUp`,
`PageDown`, `Up`, `Down`, `Left`, `Right`, `minus`, `equal`, `bracketleft`,
`bracketright`, `backslash`, `semicolon`, `apostrophe`, `grave`, `comma`,
`period`, `slash`, `CapsLock`, `Print`, `Pause`, `Menu`, `VolumeUp`,
`VolumeDown`, `Mute`, `MicMute`, `PlayPause`, `Next`, `Previous`, `Stop`.
Modifiers: `ctrl`, `shift`, `alt`, `altgr`, `super` (also `meta`, `win`,
`cmd`). Names are case-insensitive.

Keys, text and scrolling go to the focused window through a virtual keyboard
on `/dev/uinput`, which works on Wayland and X11. That needs the uinput line
of `packaging/linux/70-vibekey.rules`; without it, `vibekey status` shows
`key actions disabled` and commands, `ack` and socket events still work.

While vibekeyd runs, the unit's own key table is not used: the keys type
nothing except what is bound here. When the daemon hands the keys back to the
firmware (idle, or stopped), the firmware's table applies again.

## Default bindings

Set up for Claude Code in a terminal:

| Control | Gesture | Action | Why |
| --- | --- | --- | --- |
| key1 | any | none | Reserved for voice input (planned) |
| key2 | tap | `Return` | Confirm: accept a permission prompt or submit |
| key3 | tap | `Escape` | Cancel: interrupt or reject |
| knob | left / right | `Up` / `Down` | Move through menu options and prompt history |
| knob | press_left / press_right | `PageUp` / `PageDown` | Faster scrolling |
| knob | tap, double, hold | none | Free |

In a permission prompt: turn the knob to pick an option, press the middle key
to accept, the bottom key to reject. Any key press also marks finished turns
as seen (`sessions.ack_on_any_key`).

## LED patterns

`[lights.<state>]` for each of `waiting`, `error`, `listening`, `working`,
`done`, `idle`: `key1`, `key2`, `key3`, `knob` = `"off"`, `"solid"` or
`"breathe"`, and `steady` = keep lit LEDs on (true) or let them dim after the
unit's work time (false). Patterns, priorities and firmware behaviour are in
[LIGHTS.md](LIGHTS.md). `device.drive_lights = false` stops vibekeyd from
touching the LEDs and puts your own settings back.

## Agent hooks

`[hooks.<agent>]` maps event names to a state, `"end"` (forget the session) or
`"ignore"`. `"Event:detail"` entries match a subtype first (Claude Code's
`notification_type`). Unlisted events are ignored. `vibekey hook <agent>`
reads the hook's JSON on stdin (`hook_event_name`, `session_id`, `cwd`,
`notification_type`) and sends it to the daemon, which applies the table, so
a config change takes effect without reinstalling hooks. For an agent that
does not put the event name in its JSON, pass `--event NAME`.

Example for another agent:

    [hooks.myagent]
    start = "working"
    needs_input = "waiting"
    finished = "done"
    exit = "end"

with its hook running `vibekey hook myagent --event finished` and so on.

## Sessions and device

| Key | Default | Meaning |
| --- | --- | --- |
| `sessions.done_decay_s` | 600 | `done` fades to idle after this long |
| `sessions.working_stale_s` | 1800 | `working` with no update counts as idle after this long |
| `sessions.forget_s` | 43200 | Sessions with no update are forgotten |
| `sessions.ack_on_any_key` | true | Any key press marks finished turns as seen |
| `device.idle_handoff_s` | 300 | Hand the keys back to the firmware after this long without input and with no active agent; 0 = never |
| `device.drive_lights` | true | Drive the LEDs from agent state |

## Not configurable yet

- Profiles or layers (for example a different knob mapping per application).
- LED brightness and breathing speed per state.
- Voice input (Phase 3).
