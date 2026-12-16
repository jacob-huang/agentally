# LED indicator states

What the AU05's lights mean while `agentallyd` runs, how the state is chosen,
and how the firmware behaves underneath. Protocol details are in
[PROTOCOL.md §6](PROTOCOL.md#6-lighting-01-0b-88).

Everything below describes the **defaults**. The pattern for each state, the
hook-event mapping and the timeouts are all configurable in
`~/.config/agentally/config.toml` ([CONFIG.md](CONFIG.md)); the priority order
and the firmware behaviour are fixed.

## The lights

Four single-colour LEDs, all light amber (the colour is fixed):

| LED | Where | Key's role |
| --- | --- | --- |
| key 1 | top key | voice |
| key 2 | middle key | confirm |
| key 3 | bottom key | cancel |
| knob | knob ring | general activity |

Each can be off, solid or breathing. `agentallyd` changes the effect and,
while an agent is active, the work time (see [Firmware
behaviour](#firmware-behaviour)). Brightness is the unit's own setting (7 of
20 on ours, `agentally device set brightness`) unless a state sets its own
with `brightness = 0..20` in `[lights.<state>]`.

How per-state brightness works: the lighting record has an overall
brightness and one per LED (solid and breathing), and only the per-LED
values show in Active mode. `agentally device set brightness` writes both;
a state's own brightness goes to the per-LED values only, so the overall
value keeps the keypad's own and any computer running agentally can put it
back. Tested 2026-12-12 with the camera on the waiting pattern (peak amber
pixels): brightness 2 knob 2917, keys too dim to count; 20 knob 11675,
bottom key 4783, middle 1814; back to the keypad's own 7, knob 9972, bottom
434. A change shows within a second of saving the config. A computer with
vibekey 0.2.x leaves the per-LED values as it finds them, so after the
receiver moves to one the LEDs keep the last state's brightness until
agentally drives them again.

Breathing speed is the keypad's own (one breath in 1.3 s) unless a state
sets its own with `speed = 1..6` in `[lights.<state>]`. The record's
per-LED breathing level sets it; a higher level is slower. Measured
2026-12-12 with the camera on the breathing knob (brightness of the ring at
30 frames a second, the period from its autocorrelation):

| Level | 0 | 1 | 2 | 3 | 4 | 5 | 6 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| One breath | 0.47 s | 0.67 s | 1.27 s | 2.3 s | 3.3 s | 4.3 s | does not breathe |
| `speed` | 6 | 5 | 4 (keypad's own) | 3 | 2 | 1 | not offered |

Level 6 left the knob lit without change for 20 seconds, and the firmware
stores any higher value as 6 (8, 12 and 20 read back as 6). A state's
speed goes to keys 2, 3 and the knob; key 1's level is never written, so it
keeps the keypad's own (key 1 does not show in Active mode), and agentally
copies it back to the others when no state sets a speed or when it stops.
Tested: speed 6, 1 and back, removing `speed` from the config, and
stopping the daemon at speed 6, which left the knob breathing at 1.27 s
again. As with brightness, a computer with agentally 0.3.9 or older leaves
the levels as it finds them.

## States

With several agent sessions, the lights show the most urgent one (priority 1
wins). Default patterns (`[lights.<state>]` in the config):

| Priority | State | Meaning | Key 1 | Key 2 | Key 3 | Knob | Stays lit | Seen on our unit |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | listening | Voice input recording or transcribing ([VOICE.md](VOICE.md)) | solid (no effect, see below) | solid | solid | solid | yes | yes, 2026-12-09 and 2026-12-12 (set by hand) |
| 2 | waiting | An agent needs approval or an answer | off | breathe | breathe | breathe | yes | yes, 2026-12-08 |
| 3 | error | A turn failed | off | off | solid | breathe | yes | yes, 2026-12-12 (set by hand) |
| 4 | working | Tools running or model generating | off | off | off | breathe | yes | yes, 2026-12-08 |
| 5 | done | Turn finished, not yet acknowledged | off | solid | off | solid | yes | yes, 2026-12-08 |
| 6 | idle | Nothing active, or no sessions | off | off | off | solid | no: dims after a few seconds | knob solid yes; dimming inferred from the work-time test |

The patterns follow the keys' roles: confirm and cancel breathe when a
decision is needed, cancel lights on a failure, the voice key lights while
recording, and the knob always carries the activity. Every state has a
different pattern (unit test `lights::tests`).

Camera check on 2026-12-12, each state set by hand for 8 seconds, brightest
pixels along each key's lower edge and on the knob ring (0 to 255, low to
high over the frames): with working as the baseline, every key was flat at
about 195 to 202 (off). Error: bottom key 234 to 242 (solid), middle and top
off, knob 197 to 254 (breathing). Listening: bottom and middle keys 225 to
247 (solid; the two dips matched the plain case beside them brightening,
so the camera, not the light), knob 254 throughout (solid), top key no
brighter than off. Waiting, as a reference: bottom and middle 197 to 250
(breathing), top off.

**Key 1's LED cannot be driven on its own** (2026-12-09). Solid or breathing, work time
255 or the unit's own 10, toggled on and off seven times: it never lit, while
keys 2, 3 and the knob followed every write. The LED itself works: Studio's
"Always On" mode lights it, but that mode lights all four solid and ignores
the per-key effects (tested from Linux), so it cannot show a state. A capture
of Studio showed no other command that lights it. Every
default pattern therefore differs in keys 2, 3 and the knob alone; key 1's
column is kept so a pattern still applies if it ever responds. Listening was
first designed as key 1 + knob solid and showed only the knob.

Listening comes first because you are holding the key and need to see that
recording started; it lasts only until the text is typed, then the state
underneath shows again. It used to rank below waiting and error, and on
2026-12-09 a dictation started while Claude Code was `waiting` (its
idle-prompt notification arrives a minute after each turn) showed no
listening lights at all.

"Stays lit" means the lit LEDs use work time 255. Idle uses the unit's own work
time (10 on ours), so the knob shows for a few seconds after the change and
then goes dark, as Active mode normally behaves.

## How a session's state is set

### From Claude Code hooks

`agentally hooks install` adds `agentally hook claude` to these events in
`~/.claude/settings.json` (`agentally hooks print` shows the entries,
`agentally hooks uninstall` removes them). The hook reads the event's JSON on
stdin, prints nothing, gives up after about 100 ms and always exits 0. The
daemon maps the event with the `[hooks.claude]` config table; the defaults
are:

| Hook event | Session state |
| --- | --- |
| SessionStart | idle |
| UserPromptSubmit, PreToolUse, PostToolUse, PostToolUseFailure | working |
| PreCompact, PostCompact, ElicitationResult | working |
| PermissionRequest, Elicitation | waiting |
| Notification (`permission_prompt`, `elicitation_dialog`, other) | waiting |
| Notification (`idle_prompt`, `auth_success`) | ignored |
| Stop | done |
| StopFailure | error |
| SessionEnd | session removed |
| SubagentStart, SubagentStop | ignored |

- `idle_prompt` arrives a minute after every turn and only means "your
  turn", which done already shows. Mapped to waiting (until 2026-12-09) it
  made every finished turn breathe a minute later, indistinguishable from a
  permission prompt.
- A failed tool call (PostToolUseFailure) is routine inside a turn, so it
  counts as working; only a failed turn (StopFailure) is an error.
- Subagent events are ignored because Claude Code fires SubagentStop a few
  seconds after Stop for its own background work, in the same session, which
  would undo `done` (seen 2026-12-08: Stop at 22:58:43, SubagentStop at
  22:58:46). Inside a turn the tool events already report working.

### From Codex hooks

`agentally hooks install codex` adds `agentally hook codex` to these events in
`~/.codex/hooks.json` (or `$CODEX_HOME/hooks.json`), after any entries
already there: Codex keys its trust to each hook's place in the list, so
Orca's hooks stay trusted. Codex skips new hooks until they are trusted:
type `/hooks` in Codex once and trust the agentally entries. The daemon maps
the events with `[hooks.codex]`:

| Hook event | Session state |
| --- | --- |
| SessionStart | idle |
| UserPromptSubmit, PreToolUse, PostToolUse, PreCompact, PostCompact | working |
| PermissionRequest | waiting |
| Stop | done |
| Interrupt (you pressed Esc) | idle |
| SessionEnd | session removed |

- Codex has no failed-turn or notification event, so a Codex session shows
  error only through Orca polling, never through its hooks.
- Subagent events carry the parent's session id and are not registered;
  nor are the per-model-request events, which fire too often.
- Tested 2026-12-12 with Codex 0.172 on ser9max: a prompt went idle,
  working, done and the session ended with Codex; a permission request
  shows waiting at once. Inside Orca the hook session replaces the polled
  one, as for Claude Code.

### From pi

pi has no shell hooks; it loads TypeScript extensions. `agentally hooks
install pi` writes `~/.pi/agent/extensions/agentally.ts` (or under
`$PI_CODING_AGENT_DIR`), which passes these pi events to
`agentally hook pi`, one short process each, and waits for it only when the
session shuts down. pi loads it at its next start (`/reload` in a running
pi). `agentally hooks uninstall pi` removes it, and only if it is ours. The
daemon maps the events with `[hooks.pi]`:

| pi event | Session state |
| --- | --- |
| session_start | idle |
| agent_start, tool_execution_start | working |
| ui_prompt_start (an extension asks you something) | waiting |
| ui_prompt_end | working |
| agent_settled, run completed | done |
| agent_settled, last reply was an error | error |
| agent_settled, aborted (Esc) | idle |
| session_shutdown | session removed |

- `agent_settled` is pi's "nothing more will run by itself" event; the
  earlier `agent_end` can be followed by an automatic retry, compaction or
  queued message, so it would show done too early.
- pi asks no permissions of its own; waiting comes only from extensions
  that prompt (`ctx.ui.confirm` and the like).
- Tested 2026-12-12 with pi 1.10.0 on ser9max (`pi -p`): a prompt and a
  bash tool run each went idle, working, done, and the session ended with
  pi. Waiting, error and aborted were checked by feeding the events to
  `agentally hook pi`.
- Each session is keyed by `claude` + the hook's `session_id`; the hook's
  `cwd` is kept for `agentally sessions`.

### By hand

    agentally session waiting            # also: error, listening, working, done, idle
    agentally session end                # remove the session
    agentally session working --id foo   # a second session; default id is "manual"
    agentally sessions                   # list sessions by ID, as in the top bar

Other tools can send the same requests on the socket (see the README).

### Changes the daemon makes on its own

Defaults; see `[sessions]` in the config.

| Rule | Effect |
| --- | --- |
| A key press (`ack_on_any_key`), or a gesture bound to `"ack"` | Every `done` session becomes idle (the turn counts as seen) |
| `done` for 10 minutes | Becomes idle |
| `working` with no update for 30 minutes | Becomes idle (agent killed without a Stop hook) |
| No update for 12 hours | Session forgotten |
| `waiting` | Never decays: the user may simply be away |

Your own message to Claude Code also ends `done`, because it starts a new
turn (UserPromptSubmit → working). So to see `done`, look before you type.

## What you will see in a normal Claude Code turn

1. You send a prompt: knob breathing.
2. Claude asks for permission: middle key, bottom key and knob breathing until
   you answer, then back to knob breathing.
3. The reply finishes: middle key and knob solid.
4. You press any key: knob solid for a few seconds, then dark. Or you send the
   next prompt, which goes back to step 1.

## Firmware behaviour

Found on our unit (firmware 4.6.3) and handled by the daemon:

- **Active mode only.** The daemon drives the LEDs only when the unit's
  lighting mode is Active (mode 2, called Work Mode in Studio's help). In Always
  On or Always Off it leaves them alone, logs `lighting mode is N (not Active)`
  once, and `agentally status` says "not driven".
- **Work time.** In Active mode each LED shows its effect for its work time
  after a write to that LED, then goes dark, though the record still reads the
  effect back. Work time 10 lasted a few seconds; 255 keeps the LED lit. The
  daemon writes work time before the effect, so each change restarts the LED.
- **No lights while handed back.** After the idle handoff (host-online `00`),
  effect writes are acknowledged but not shown. So the daemon never hands back
  while any session is non-idle, takes control again if a session becomes
  active while handed back, and starts the 5-minute idle clock only once every
  session is idle.
- **Only changed fields are written,** as Ulanzi Studio does, at most one burst
  every 250 ms. The record is re-read once a minute to catch changes made
  elsewhere.
- **Restore on exit.** On first contact the daemon saves your effects and work
  times to `$XDG_STATE_HOME/agentally/original-lights.json` (default
  `~/.local/state`) and puts them back when it stops, including when it was
  handed back. If it stopped while the receiver was on another computer, or
  crashed, the next start restores from that file. Our
  unit's originals: key 1–3 breathing, knob solid, work time 10 on all four.
- **Moving between computers** (a KVM switch, or carrying the receiver). The
  computer you leave cannot restore anything, so while a daemon drives the
  LEDs it keeps your original effects on the key unit itself, encoded in
  key 1's work time (160 to 240; that LED ignores the field in Active mode).
  The next agentallyd reads the marker on connecting and uses those as the
  settings to restore, whichever computer stops its daemon. Work times are
  not encoded: a computer that never saw the originals restores 10, the
  unit's own value. A pattern left by an agentally version without the marker is
  replaced by our unit's originals. (Tested on the unit 2026-12-09 by killing
  the daemon and deleting its saved file.)
- **Changed elsewhere.** If the record has no marker after a reconnect and
  differs from what the daemon last wrote, you changed the lighting elsewhere
  (Ulanzi Studio), and that becomes what is restored on exit. While the marker
  is there, changes by Studio's Agent Sync are ignored: it only writes its own
  status patterns.
- **Stuck lights.** Seen five times (noticed on the evening of 2026-12-08, the
  morning of 2026-12-09, the evening of 2026-12-10, and the mornings of
  2026-12-13 and 2026-12-16): the unit shows no light at all while it
  acknowledges every write and reads back the right record (mode, brightness,
  work time), so the daemon cannot detect it. Keys, knob and microphone keep
  working. Run `agentally fix-lights` first: it tries the software fixes we
  know one at a time and saves a report. None has worked yet (2026-12-13 and
  2026-12-16: all five tried, lights still dark on camera). Then unplug the
  charging cable, turn the key unit off, wait 15 seconds and turn it on; the daemon
  lights it again by itself. With the cable in, the switch does not turn
  the unit off: twice on 2026-12-13 the receiver never saw it go offline
  and it went on answering queries. Cause not known yet. Not the charger (the
  second time the unit was on battery) and not our light writes (the first
  time, agentally had never sent one). A short deep sleep does not cause it
  either (tested 2026-12-10), nor does the receiver losing power (it had
  power all night on 2026-12-13). The 2026-12-10, 2026-12-13 and 2026-12-16
  cases all followed hours with the receiver on the Mac mini, handed back
  after its idle timeout. On 2026-12-16 a camera showed the knob lit through
  the whole handback and dark within 7 minutes of the KVM switch that ended
  it. It does not happen every time: a 10-hour handback on 2026-12-13/14 and
  twelve quick switches on 2026-12-16 left the lights working.
  Tests so far and plan in [PROTOCOL.md](PROTOCOL.md#stuck-lights-test-plan).

## Checking what the daemon thinks

    agentally status        # agent state, session count, effect per LED, lighting mode
    agentally monitor       # live events, including "agent state → …"
    journalctl --user -u agentallyd

The journal logs each session change with the hook event behind it and each
change of the overall state with the pattern written:

    session claude/cd3a1313: working → done (Stop)
    agent state done → LEDs [0, 1, 0, 1]
    key press: finished turns acknowledged

Patterns are `[key 1, key 2, key 3, knob]` with 0 off, 1 solid, 2 breathing.
`agentally status` shows the effects as written, which can lead the device by up
to half a second.

## Not done yet

- Default hook tables for agents other than Claude Code, Codex, pi, Gemini
  CLI, Qwen Code, Factory Droid, Copilot CLI and opencode (add your own
  `[hooks.<agent>]`, see CONFIG.md).
