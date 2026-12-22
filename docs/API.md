# Socket API

agentallyd serves a small local API so you can build your own tools on it:
a status-bar module, a Stream Deck page, a notification, a tmux line, or a
coding agent agentally has no hooks for. It is what agentally's own menus,
the GNOME top-bar extension and the agent hooks use.

This page describes **API version 1**. A runnable example, tested in CI:
[`examples/waybar`](../examples/waybar), a Waybar module in about 200 lines of
standard-library Python.

To configure agentally, edit its config file instead ([CONFIG.md](CONFIG.md));
there is no API for that.

## Connecting

A Unix stream socket, one JSON object per line (UTF-8, `\n`) in each
direction. Send a request, read one reply; a connection can carry several
requests in turn. After `subscribe` the connection only carries events
until you close it.

| Where | Path |
| --- | --- |
| `$AGENTALLY_SOCKET` if set | that path |
| Linux | `$XDG_RUNTIME_DIR/agentally/agentallyd.sock` |
| macOS | `~/Library/Application Support/agentally/agentallyd.sock` |
| neither | `<temp dir>/agentally-<user>/agentallyd.sock` |

The socket is readable and writable by your user only. Try it (`-N`
closes the connection after the request, so `nc` exits after the reply):

    printf '{"cmd":"status"}\n' | nc -N -U "$XDG_RUNTIME_DIR/agentally/agentallyd.sock"

or from the command line: `agentally status --json` prints the `status`
reply and `agentally monitor --json` the event stream, one line per
event.

## Versions and compatibility

`ping`, `status` and `subscribed` carry `"api": 1`. Within API 1, changes
only add: new requests, new fields, new event kinds, new values where a
list says so. A breaking change would make it 2. So a client should:

- ignore fields it does not know, and skip events whose `kind` it does not
  know (agentallyd 0.3.16 added the `config` event; a client that drops
  its connection on unknown lines breaks then);
- treat a missing `api` as 0: agentallyd before 0.3.16, which speaks the
  same API 1 without saying so (its `ping` has `"protocol": 1`);
- expect `{"type":"error","message":"bad request: …"}` for a request an
  older agentallyd does not know.

Only what this page lists is covered. Requests marked internal, and status
fields not listed below, may change in any release.

## Requests

| Request | Reply |
| --- | --- |
| `{"cmd":"ping"}` | `{"type":"pong","api":1,"protocol":1,"daemon":"0.3.16"}` |
| `{"cmd":"status"}` | `{"type":"status","status":{…}}` ([fields](#status)) |
| `{"cmd":"sessions"}` | `{"type":"sessions","sessions":[…]}` ([fields](#sessions)) |
| `{"cmd":"subscribe"}` | `{"type":"subscribed","api":1}`, then [events](#events) |
| `{"cmd":"session.update","source":"myagent","id":"s1","state":"waiting","cwd":"/p/web"}` | `{"type":"ok"}` |
| `{"cmd":"session.end","source":"myagent","id":"s1"}` | `{"type":"ok"}` |
| `{"cmd":"hook","agent":"myagent","event":"Stop","session_id":"s1","cwd":"/p/web","detail":"…","tool":"Bash"}` | `{"type":"ok"}` |
| `{"cmd":"orca.show","handle":"…"}` | `{"type":"ok"}`, or an error |
| `{"cmd":"focus","app":"firefox","names":["org.mozilla.firefox"]}` | `{"type":"ok"}` |
| `{"cmd":"voice.deliver","mode":"orca"}` | `{"type":"ok"}`, or an error |
| `{"cmd":"device.use","device":"siri_remote"}` | `{"type":"ok"}`, or an error; `"auto"` means automatic (the present device used last) |
| `{"cmd":"device.setup","device":"siri_remote"}` | `{"type":"ok"}` once the device is active, or an error (unknown id, no driver); the device counts as set up after its first press |
| `{"cmd":"device.remove","device":"siri_remote"}` | `{"type":"ok"}` once the device is removed, or an error (unknown id, no driver, not set up, the AU05 while no other device is set up, or the unpairing failed, which changes nothing); see below |

- **session.update** creates or updates one agent session. `source` (your
  tool or agent's name) and `id` identify it; `state` is one of the
  [states](#agent-states); `cwd` is optional and names the session in the
  menus. An optional `event` is logged and becomes the session's `event`
  and, in words, its `reason`.
- **session.end** forgets it. Sessions you never end fade by themselves:
  `done` turns `idle` after `sessions.done_decay_s`, a `working` session with
  no update for `working_stale_s` counts as idle, and any session with no
  update for `forget_s` is dropped ([CONFIG.md](CONFIG.md#sessions-and-device)).
- **hook** sends a raw event of your agent instead and lets the user's
  config decide what it means: `[hooks.myagent]` maps event names (and
  `"Event:detail"`) to states, `end`, `settle` or `ignore`. Use this when
  users may want to change the mapping; `agentally hook myagent` sends one
  from a hook command, reading the agent's hook JSON on stdin. The optional
  `tool` (the payload's `tool_name`) goes into the session's `reason`:
  "asks to run Bash". Any `hook` request also tells agentallyd that the
  agent's hooks work (see `problems`).
- **orca.show** brings the Orca terminal of a listed session to the front;
  only the `orca` handle of a current session is accepted.
- **focus** tells agentallyd which application has the focus, for
  per-application profiles (`app` its id or window class, `names` more
  names to match; `""` for none). GNOME and macOS do this themselves.
- **voice.deliver** switches where dictation goes until agentallyd
  restarts: `type`, `orca`, `command`, or `default` (back to the config).
- **device.remove** takes a set-up device off this computer: on Linux
  the daemon unpairs the Siri Remote in BlueZ (on macOS the client has the
  user forget it in Bluetooth settings first), the device is no longer
  set up, and if it was active the daemon switches to another set-up
  device (most recent first) or to automatic. A choice of the removed
  device becomes automatic. The daemon then publishes the status and an
  `active_device` event. It does the same on its own, without unpairing,
  when Linux's BlueZ answers and lists no paired Siri Remote while the
  remote is set up.

Internal, used by agentally's own commands and not covered by the
compatibility rules: `keys.refresh` (`agentally keys --refresh`),
`lights.repair` (`agentally fix-lights`) and `device.settings`
(`agentally device`). These write to the keypad; each is a fixed command,
and no request sends frames of its own.

## Agent states

Most urgent first; the LEDs and the menus show the most urgent across all
sessions: `listening` (dictation), `waiting` (an agent needs you), `error`
(a turn failed), `working`, `done` (a finished turn not yet seen), `idle`.

## Status

The stable fields of `status`:

| Field | Meaning |
| --- | --- |
| `api` | API version |
| `daemon` | agentallyd's version |
| `connected` | the active device is there: the AU05's USB receiver is present and open; the Siri Remote is paired and followed (Linux, also while its link sleeps) or was connected within the last 30 s (macOS); the PicoKey's keyboard interface is plugged in and open |
| `conflict` | why a present receiver is left alone (macOS: Ulanzi Studio is running), or `null` |
| `device_error` | why the active device gives no input although it may look connected, or absent |
| `key_unit_online` | the keypad answers over the radio link (`null`: not known yet) |
| `mode` | `vendor` (agentallyd drives the keys and lights) or `native` (handed back to the keypad after idle) |
| `battery` | `{"millivolts":4100,"percent":80,"charging":true}`, or `null` |
| `agent_state` | the most urgent [state](#agent-states) across sessions |
| `sessions` | how many sessions there are |
| `config_path` | the config file agentallyd reads |
| `config_error` | why that file was not applied (the previous config is in effect), or `null` |
| `voice_deliver` | where dictation goes: `type`, `orca` or `command` |
| `voice_error` | the last dictation failure, cleared by the next success, or `null` |
| `focus_app` | the focused application as last reported, or `null` |
| `profile` | the bindings profile in effect for it (`null`: the base bindings) |
| `update` | a newer agentally release, if the last check found one |
| `problems` | what is wrong now, `[{"kind":"hooks","text":"Codex hooks are not reporting (Orca saw it work in web-shop)"}]`; absent when nothing is. `kind` is `config`, `key_actions`, `input_grab`, `device` (the active device's `device_error`) or `hooks` (more may come); `text` is one line for people. `hooks`: Orca saw the agent start working and its hooks did not report within 90 s; cleared by its next hook |
| `device` | the active device, `{"id":"au05","name":"Ulanzi Vibekey AU05","controls":["key1","key2","key3","knob"],"lights":true,"battery":true,"settings":true,"automatic":false}`, or `null`; absent from older daemons |
| `devices` | every device the daemon knows, `[{"id":"au05","name":"Ulanzi Vibekey AU05","set_up":true,"present":true,"active":true,"supported":true}]` (`supported`: this daemon has a driver for it); absent from older daemons |

Device ids are `au05`, `siri_remote` and `picokey`. Treat a missing `device` as the
AU05.

## Sessions

Each entry of `sessions`, in no particular order:

| Field | Meaning |
| --- | --- |
| `source`, `id` | who reported it and its id: together, the session |
| `agent` | the kind of agent (`claude`, `codex`, `pi`, `gemini`…), for its look |
| `state` | its [state](#agent-states) |
| `n` | a short number for people, kept while the session lives (0: agentally's own, such as dictation) |
| `mark` | `n` as one character (`1`-`9`, `A`-`Z`, `a`-`z`, `*`), `""` for 0; the menus show it in the agent's mark |
| `cwd` | its folder, or `null` |
| `orca` | its Orca terminal handle (for `orca.show`), or `null` |
| `pids` | the process that reported it and those above it, nearest first (may be absent) |
| `tty` | its terminal, such as `/dev/pts/3` (may be absent) |
| `updated_ms_ago` | milliseconds since its last update |
| `reason` | why it is in its state, in words: `asks to run Bash`, `finished its turn`, `went quiet while working` (no update for `working_stale_s`), `working, says Orca` (seen only through Orca); may be absent |
| `event` | what set the state: the hook event (`PermissionRequest`, `Notification:permission_prompt`), `orca:<state>`, `manual` or `timeout`; may be absent |

## Events

Each line after `subscribed` is
`{"type":"event","t_ms":<Unix time in ms>,"event":{"kind":…}}`. A `device`
event, and a `battery` event if the battery is known, come first with the
current state.

| `kind` | Fields | When |
| --- | --- | --- |
| `agent` | `state` | the most urgent state changed |
| `sessions` | `count` | a session appeared, ended, or changed state, kind, folder, terminal or (unless working) reason, or the hook problems changed: read `sessions` (and `status`) again |
| `device` | `connected`, `key_unit_online`, `mode` | the receiver, the keypad's link or the mode changed; for another active device, `connected` |
| `battery` | `battery` | level or charging changed |
| `config` | `error` (`null`: applied) | the config file was read again |
| `button` | `button` (`key1` top, `key2` middle, `key3` bottom, `knob` press), `pressed` | a press or release |
| `knob` | `delta` (+1 per step clockwise, -1 counter-clockwise) | a turn |
| `gesture` | `control`, `gesture` (`tap`, `double`, `hold`, `release`, `left`, `right`, `press_left`, `press_right`) | a gesture was recognised, whether or not it is bound |
| `voice` | `state` (`recording`, `transcribing`, `delivered`, `empty`, `cancelled`, `error`), `detail` | dictation progress; `detail` is the text when delivered, the reason on error |
| `voice_deliver` | `mode` | dictation delivery was switched |
| `profile` | `name` (`null`: base bindings), `app` | the bindings profile changed with the focus |
| `control` | `device`, `control`, `pressed` | a control of a device was pressed or released (any device; the AU05 also sends `button`) |
| `control_turn` | `device`, `control`, `delta` | a turning control moved (the AU05 also sends `knob`) |
| `control_gesture` | `device`, `control`, `gesture` | a gesture on a control of any device (the AU05 also sends `gesture`) |
| `active_device` | `device` (`null`: none) | the active device, or how it was chosen, changed (`device.use`), the active device was set up, or a device was removed (`device.remove`, or on Linux unpaired some other way): read `status` again |

Clients skip events whose `kind` they do not know, so older clients ignore
the `control*` and `active_device` events.

Status bars want `agent`, `sessions`, `device`, `battery` and `config`:
read `status` and `sessions` again after each. Tools that act on the
keypad want `gesture`. A gesture bound to `"none"` in the config does
nothing but this event, so a control can be handed to your tool:

    [bindings.key3]
    double = "none"

## Security

Anything running as your user can use the socket, as it can use the rest of
your account; nothing else can. No request types keys or runs commands:
the config file does that, and only the user edits it. There is no network
access.

## In Rust

The types are in the `agentally-api` crate of this repository
(`Request`, `Message`, `Event`, `Status`, `SessionInfo`), with
`agentally_api::API_VERSION`. It is not on crates.io; depend on it by git
if you need it.
