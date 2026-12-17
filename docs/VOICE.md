# Voice input

Speak into the AU05 and the text is typed where the cursor is, without
pressing Return, so a misheard command is never submitted unseen. To send it
straight away, finish with the middle key instead: it waits for the text,
then presses Return. Outside dictation the middle key is a plain Return.

| Gesture (default) | What happens |
| --- | --- |
| Hold the top key (key1) | Push-to-talk: speak while holding, release to transcribe and type |
| Double-tap the top key | Hands-free: speak; press the top key once more to finish |
| Middle key (key2, tap or hold) while recording | Finish and submit: the text is typed, then Return |
| Middle key just after releasing the top key | Return once the text being transcribed is typed |
| Middle key within 30 s of a dictation sent to Orca | Enter in that Orca terminal, not the focused window |
| Bottom key (key3) while recording | Throw the recording away; nothing is typed and Escape is not sent |

While recording and transcribing the middle key, bottom key and knob are
solid (the `listening` state, [LIGHTS.md](LIGHTS.md); it outranks every other
state, and the top key's own LED cannot be lit by the host). A failure shows the `error`
pattern for 4 seconds and the reason in `agentally status`.

All of this is configurable (`[voice]`, `[voice.stt]` and the `voice` /
`voice_toggle` actions, see [CONFIG.md](CONFIG.md#voice-input)).

## Setup

agentally records and types; a speech-to-text service turns the audio into
text. The default is a local [whisper.cpp](https://github.com/ggml-org/whisper.cpp)
server, so audio never leaves the machine:

    agentally setup                       # or: agentally setup --model base.en

The server is part of the package (on macOS it uses the GPU). Setup downloads
the model to `~/.local/share/agentally/models/` and starts the user service
`agentally-whisper` (on macOS a login agent), which listens on
`127.0.0.1:8178`. agentallyd itself needs
no restart; it talks to whatever answers at `voice.stt.url`. The server
lives as long as agentallyd: on Linux it starts, stops and restarts with
`agentallyd.service`; on both, "Quit agentally" (`agentally stop`) stops it
and `agentally start` starts it again.

| Model | Size | 11 s clip on a Ryzen 7 255, 8 threads | Notes |
| --- | --- | --- | --- |
| `base.en` | 142 MB | 0.6 s with model load | Fast, slightly weaker on punctuation and jargon |
| `small.en` | 466 MB | 1.8 s with model load, 1.2 s from the running server | Default; about 730 MB resident |

Other models (`medium.en`, `large-v3-turbo`, multilingual ones without `.en`)
work the same way: `agentally setup --model large-v3-turbo`, and set
`voice.language` if you do not speak English.

### Other services

Any OpenAI-compatible transcription endpoint works (multipart `POST` with
`file`, `model`, `language`, `prompt`, `response_format=json`; reply
`{"text": …}`): faster-whisper servers such as speaches, a whisper server
elsewhere on the network, or OpenAI:

    [voice.stt]
    url = "https://api.openai.com/v1/audio/transcriptions"
    model = "whisper-1"
    api_key_env = "OPENAI_API_KEY"      # set in agentallyd's environment

Or run a program per recording:

    [voice.stt]
    backend = "command"
    command = "whisper-cli -m ~/.local/share/agentally/models/ggml-base.en.bin -nt -np -f \"$AGENTALLY_WAV\""

## Orca

With `deliver = "orca"` the text goes to an agent's Orca terminal through
`orca terminal send`, whether or not Orca is the focused window:

    [voice]
    deliver = "orca"

- The agentally hook runs inside the agent's terminal and reports
  `ORCA_TERMINAL_HANDLE` and `ORCA_CLI_COMMAND`; `agentally sessions` shows
  `[orca term_…]` for such sessions.
- Agents without the agentally hook (Codex, other Orca terminals) are found
  by polling Orca (`[orca] poll_s`, see [CONFIG.md](CONFIG.md#orca)).
- Target: the agent you last picked with a knob tap (`orca_next`, for
  `orca.select_s`, 5 minutes), else a session that waits for you (`waiting`
  or `error`), else the most recently active session with an Orca
  terminal.
- The text is written to the terminal as is (no keyboard layout, so accented
  letters work). A submit (`voice_submit`, `voice.submit`) uses `--enter`:
  Orca pastes the prompt and presses Enter.
- With no session in an Orca terminal, the text is typed as usual.

## Choosing the delivery

Three levels, the most specific wins:

1. **Per gesture:** a voice binding can name its own delivery, e.g. hold to
   send to Orca and double-tap to type at the cursor:

       [bindings.key1]
       hold = { voice = "hold", deliver = "orca" }
       double = { voice = "toggle", deliver = "type" }

2. **Runtime switch** (until agentallyd restarts): the **Dictation**
   submenu in the top-bar, tray and menu-bar menus (it says where
   dictation goes now, and offers the config's choice back after a
   switch), double-tap the knob (`voice_deliver_toggle`, flips between
   typing and Orca with a desktop notification), or

       agentally voice deliver orca       # type, orca, command
       agentally voice deliver default    # back to the config
       agentally voice deliver            # show the current one

3. **Config:** `voice.deliver`.

`agentally status` shows the current delivery (`voice delivery orca`), and
`agentally monitor` prints `voice delivery → …` on each switch.

## How it works

1. **Key down.** If the key has a voice binding, agentallyd starts
   `pw-record` on the microphone straight away. With `voice.source = "auto"`
   that is the AU05's own (found by name in `pw-dump`) while the AU05 is the
   active device, and the system's default input while another device is
   active (or none); a name in `voice.source` is used on every device. The hold is only recognised after
   `gestures.hold_ms` (500 ms), and starting at key-down keeps the first
   syllable. On macOS agentallyd records by itself, with the Microphone
   permission; without it macOS delivers silence. If the press turns out to be something else (a tap), the audio is
   thrown away.
2. **Hold recognised** (or double-tap): the `listening` LEDs come on.
3. **Release** (or the second press in hands-free mode): capture continues
   for 250 ms, then stops. The recording is checked: shorter than
   `voice.min_ms` or quieter than `voice.silence_dbfs` is dropped, because
   whisper models invent sentences for silence. Otherwise it is raised towards
   -1 dBFS (the AU05 mic is quiet: speech around -40 dBFS) and sent as a
   16 kHz mono WAV.
4. **Text.** Non-speech tags (`[BLANK_AUDIO]`, `(music)`) are removed, lines
   joined, and the text typed on the virtual keyboard, followed by a space.
   Curly quotes, dashes and ellipses become ASCII; other characters the US
   layout cannot type are left out (and counted in the journal).

The microphone is open only while a voice key is down or a recording runs.
Transcripts are not written to the journal (only their length); `agentally
monitor` shows them as `voice delivered: …` events.

## Checking

    agentally monitor          # voice recording / transcribing / delivered: … / empty / error
    agentally status           # "voice input  last attempt failed: …" after a failure
    journalctl --user -u agentallyd -f
    journalctl --user -u agentally-whisper -f

Journal lines for one dictation:

    voice: recording (push-to-talk)
    voice: 3.4 s at -41 dBFS (+18 dB) → 52 characters in 0.7 s

Test the service alone:

    curl -s http://127.0.0.1:8178/v1/audio/transcriptions \
      -F file=@some-recording.wav -F model=whisper-1

| Symptom | Cause |
| --- | --- |
| `error: … Connection refused (is the speech-to-text server running?)` | `systemctl --user status agentally-whisper` |
| `empty: … below voice.silence_dbfs` | Speaking too far away or the capture level is very low; lower `silence_dbfs` or raise the AU05 capture volume (`wpctl set-volume <id> 1.0`) |
| `error: no audio captured` | The AU05 source vanished (re-plugged); the next press looks it up again |
| Nothing typed but `delivered` | Key actions are disabled: see `key actions` in `agentally status` |
| Accented letters missing | Typing goes through a US-layout virtual keyboard; use `deliver = "command"` with a clipboard tool |

## Tested on the unit (2026-12-09, small.en)

| Test | Result |
| --- | --- |
| Hold, speak 7.9 s, release | Typed at the Claude Code prompt 1.5 s after release (transcription 1.3 s) |
| Double-tap, speak 11.1 s, press again | Typed, transcription 1.3 s |
| Hold, speak, bottom key | Discarded: nothing typed, no Escape |
| Product names | "Ulanzi Vibe Key" heard as "ULEZY, WAPKEY" until it was added to `voice.prompt`; then "Ulanzi, vibekey, AU05" in most takes |
| Listening LEDs during a dictation started while an agent was waiting | Middle, bottom and knob solid while held, back to waiting after the text |
| Double-tap, speak 6.8 s, hold the middle key | Typed and submitted 1.3 s after the hold (`voice_submit`) |
| Hold the top key, speak 5 s, release, hold the middle key at once (hold registered 0.8 s after release, before the text) | Return waited for the text and followed it |
| `deliver = "orca"`, Chrome focused: hold, speak, release | Text in the Orca prompt of this session, nothing typed in Chrome |
| `deliver = "orca"`, Chrome focused: double-tap, speak, tap the middle key | Sent to the Orca session with Enter 2.2 s after the tap |
| After a 30 s idle handoff: hold the top key, speak, release | The wake press counted: recording started 1 s after the press, 4.2 s transcribed in 1.0 s and sent to Orca |
| Knob double-tap, repeatedly | Delivery flips type ↔ orca at the gesture; the notification replaces the previous one at once (it queued for seconds before `--replace-id`) |

Speech level at desk distance was -43 to -46 dBFS (normalised by +19 to
+26 dB). Names whisper does not know are best fixed with `voice.prompt`;
what is still wrong after that goes in `[voice.replace]`.

### small.en or large-v3-turbo (2026-12-09)

The same 80 s recording (three sentences read twice) sent to both models
on the ser9max (8 threads, CPU only), with the quantised
`large-v3-turbo-q5_0`:

| | small.en | large-v3-turbo |
| --- | --- | --- |
| 6 s of speech | 1.0 s | 6.4 s |
| 30 s of speech | 2.7 s | 13.3 s |
| With the default prompt | "vibekey D", "knob tab", "OkaNext" | "Vibe Key D", "knob tab", "ORCA next", and an invented "Thank you." |
| With "vibekeyd, GitHub, Orca, knob tap, crate" added to the prompt | "vibekeyd", "GitHub", "knob tap", "OrcaNext" | "Vibe Key D", "knob tap", "Orca next", "Thank you." |

large-v3-turbo takes about as long as the speech on this CPU and adds
words; extending `voice.prompt` gained more than the bigger model. It also
transcribed a desktop text-to-speech voice in the background that small.en
ignored. small.en stays the default.

### Parakeet TDT v3 (2026-12-09)

NVIDIA's Parakeet TDT 0.6B v3 (the model behind Orca's built-in dictation)
runs with whisper.cpp's `parakeet-cli` and `ggml-parakeet-tdt-0.6b-v3-q8_0.bin`
from `ggml-org/parakeet-GGUF` (Orca's own GGUF does not load: "bad magic").
Same recordings, timings include loading the model on every run:

| | Parakeet TDT v3 | small.en + extended prompt |
| --- | --- | --- |
| 6 s of speech | 0.6 s, "In the LiveKey D, create…" | 1.1 s, "Create and push the branch to GitHub." |
| 30 s of speech | 1.7 s, "Olen Z vibe key AU05 WiPKey test one… WiPey D… knob tab to Oka Next" | 2.7 s, "Ulanzi Vibe Key AU05, vibekey, test1… vibekeyd… knob tap to OrcaNext" |
| 80 s of speech | 4.8 s, no punctuation, "AU zero five", "T O M L" | 4.8 s, punctuated, "AU05" |

Parakeet is faster but takes no prompt, so product names come out
differently wrong in every take, too varied for `[voice.replace]`. For
dictation full of tool and project names small.en with `voice.prompt`
wins. It would be used through `[voice.stt] backend = "command"` with
`parakeet-cli -m … -t 8 -np -f "$AGENTALLY_WAV"`.
