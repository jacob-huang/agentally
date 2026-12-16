# AU05 Vibe Key protocol (merged notes)

Merged from halokey `docs/02-protocol-notes.md`, au05ctl `docs/PROTOCOL.md`,
ulanzi-vibekey `docs/hardware_protocol.md`, olanzi `docs/02-vibekey-protocol.md`
and vibekey-lite `docs/protocol.md` (clones in `refs/`, not committed), then
checked against our own unit.

Status labels:

- **OURS**: confirmed on our unit (serial `202609081030`, receiver and key unit
  firmware 4.6.3, Ubuntu 26.04, kernel 7.0). Evidence in `fixtures/` or
  `docs/descriptors/`.
- **OTHERS**: confirmed on hardware by at least one other project, not yet by us.
- **STATIC**: derived from vendor binaries only.
- **CONFLICT**: sources or our unit disagree; see note.
- **OPEN**: nobody has established it.

Offsets are zero-based into the 64-byte plaintext unless stated otherwise.

## 1. USB

| Fact | Status |
| --- | --- |
| Composite device `fff1:00dd`, full speed, strings `AU05`/`AU05`, serial is a 12-digit date-like string | OURS |
| If 0 AudioControl, if 1 AudioStreaming: 2 ch, 48 kHz, S16_LE (alt 1) or S24_3LE (alt 2), iso EP `0x83` IN | OURS (`docs/descriptors/asound-stream0.txt`) |
| Mic feature unit reports a 0..8191 volume range; kernel warns "Unlikely big volume range" | OURS |
| Mic streams continuously; holding the top (voice) key does not gate or change it, in heartbeat mode | OURS (`tools/micgate.py`, `fixtures/2026-12-08-mic-gating.jsonl`) |
| Left and right channels are identical (mono mic duplicated) | OURS |
| Level is low at default gain: speech RMS 100-420 of 32767 (about -38 dBFS peak block), noise floor RMS ~7 (-73 dBFS) | OURS |
| If 2 HID standard input, 165-byte descriptor, EP `0x82` IN 24 B / `0x02` OUT 16 B | OURS |
| If 3 HID vendor, 36-byte descriptor, usage page `0xFFFC` usage 1, report `0x55`, 63 B in + 63 B out, EP `0x81`/`0x01` 64 B | OURS |
| Linux evdev nodes: `AU05 AU05 Consumer Control`, `Mouse`, `Keyboard`, all from if 2 | OURS |

### Interface 2 reports

| ID | Collection | Layout | Status |
| --- | --- | --- | --- |
| `0x01` | Consumer | one 16-bit usage (0..0x3FF) | OURS (descriptor) |
| `0x02` | Mouse | 5 button bits + pad, X i8, Y i8, wheel i8, AC Pan i8 | OURS (descriptor). olanzi says 3 button bits; descriptor says 5 |
| `0x03` | Keyboard | modifier byte, reserved, 6-key array 0..0xA4; 5-bit LED output | OURS (descriptor) |

The "voice key" quirk is not a special report: the firmware sends keyboard
usage `0x01` (ErrorRollOver) in report 3, which the kernel drops. Any slot
bound to `0x01` behaves this way. OURS: with the middle key bound to `0x01`,
hidraw shows `03 00 00 01 00 00 00 00 00` on press and all zeros on release,
and no evdev event is produced. A modifier combo is sent as two reports on
press (modifier first, then modifier + key) and two on release (key up, then
modifier up): Super+E = `03 08 00 00…`, `03 08 00 08…`, `03 00 00 08…`, `03 00…`. **CONFLICT on naming**: ulanzi-vibekey calls
it "report 0x03, usage 0x01" and treats it as a dedicated voice key; olanzi and
our key table show it is just slot binding `0x01`.

## 2. Idle disconnect loop

ulanzi-vibekey reports a disconnect/re-enumerate every 3.5-4 s when no host
holds the HID nodes open. **CONFLICT**: on our unit (fw 4.6.3) the kernel log
shows one enumeration at plug-in and no disconnects for 15+ minutes with nothing
holding the nodes and the mic not streaming. Possibly fixed in firmware; still
to test with the key unit powered off.

## 3. Vendor channel framing

| Fact | Status |
| --- | --- |
| Report = `0x55` + first 63 bytes of TEA-ECB(64-byte plaintext) | OURS (replies decrypt, requests accepted) |
| TEA, 32 rounds, delta `0x9E3779B9`, LE words, key `ca ba a5 ca 6d 8a 2a bc ba 9e 5a ca ca 8b b8 9b` | OURS (`tools/au05cap.py selftest` + live replies) |
| Only 7 blocks (56 B) of a received frame decrypt; bytes 56..62 are lost | OURS (au05ctl says 57..63 sent plain; olanzi/vibekey-lite say last block truncated; behaviourally equivalent: keep meaningful data below offset 56) |
| `TEA(00×8) = 38 90 c4 99 a3 60 aa ad` (the "repeating pattern") | OURS |

Header: `b0` = cmd in low 5 bits, flags in top 3 (`0x80` = reply);
`b1` = group; `b2` = opcode; `b3` = access (`0x01` GET, `0x04` SET, `0x02` used
by some SET builders, `0x00` for actions; reply sets `0x10`, so `0x11` = GET
reply, `0x14` = SET ack).

| cmd | Handled by | Answers when key unit is off |
| --- | --- | --- |
| `0x06` | receiver (dongle) | yes (OURS) |
| `0x01` | key unit over the radio link | no (OURS: timeouts while status = 0) |
| `0x0B` | unsolicited notices from device | - |

## 4. Read-only queries (all OURS, 2026-12-08, `fixtures/2026-12-08-readonly-queries.txt`)

| Query | Reply payload on our unit | Meaning |
| --- | --- | --- |
| `06 03 0a 01` key unit online | `01` (earlier `00` while asleep) | 1 online, 0 offline. Receiver always replies |
| `06 02 03 01` receiver version | `41 00 00 16 28 00 04 06 03 26 09 29 09 10` | fw at 10..12 = 4.6.3 |
| `01 04 04 01` key unit version | `41 00 00 28 28 01 04 06 03 26 09 29 09 10` | fw 4.6.3; byte 7 differs (`16` vs `28`), byte 9 `00` vs `01`: probably role/hw id (OPEN) |
| `01 01 02 01` battery | `09 10 64 00 de 01 01` | 4105 mV u16le @4, 100 % u16le @6, charging @10 = 1; bytes 8-9 OPEN |
| `01 0b 89 01` hooks mode | (empty) = 0 | AI hooks off |
| `01 0b 88 01` lighting | `00 00 02 07 02 \| 0a 02 07 07 02 \| 0a 02 07 07 02 \| 0a 02 07 07 01 \| 0a 02 07 07` | see section 6 |
| `01 01 90 01` noise reduction | `00 64 00 64` | level 0 @4, u16 100 @5, u16 100 @7 |
| `01 01 0d 01` standby state | 0 | |
| `01 01 2c 01` standby delay | `2c 01` = 300 s | |
| `01 01 42 01` sleep delay | `10 0e` = 3600 s | |
| `01 01 2a 01` mic enable flag | 0 | flag does not gate the USB mic (halokey); meaning OPEN |
| `01 01 34 01`, `01 06 20/21/31/40/51 01` | all zero | knob switch, brightness, AI button, all key functions, motor, audio button mode: unused on AU05 or zero |

## 5. Key table (slot bindings)

`GET 01 06 50 01 <slot>` → `81 06 50 11 <slot> 01 <n> (<type|sign<<7> <value>)×n`.
`SET 01 06 50 04 <slot> 01 <n> pairs` → ack `81 06 50 14 …` (OTHERS: olanzi,
au05ctl, vibekey-lite; persistence across power cycle OTHERS, not OURS yet).
Type `0x02` = keyboard usage, `0x03` = modifier bitmask (`01` LCtrl, `02`
LShift, `04` LAlt, `08` LGUI, `10..80` right-hand), `0x07` = mouse (code N =
button N+1, `05`/`06` wheel up/down; halokey). Up to 4 pairs.

| Slot | Control | Factory (others) | **Our unit today** |
| --- | --- | --- | --- |
| 0 | top key | `02 01` (ErrorRollOver) | `03 08` + `02 08` = **Super+E** |
| 1 | middle key | `02 28` Enter | `02 01` (ignored by OS) |
| 2 | bottom key | `02 29` Escape | `02 29` Escape |
| 3 | knob press | `02 46` PrintScreen | `02 01` |
| 4 | knob right | `02 4f` Right (olanzi) / wheel (vibekey-driver) | `02 01` |
| 5 | knob left | `02 2a` Backspace (olanzi) / wheel | `02 01` |

Type `0x03` is a modifier bitmask, not "system/multimedia" as olanzi
guessed: slot 0 = `03 08` + `02 08` types Super+E (`03 08 00 08…` on
interface 2, section 1) (OURS). The user set it in Ulanzi Studio on macOS as
Cmd+E (Orca's voice dictation shortcut); Cmd and Super are the same bit
(`0x08`, Left GUI), so Studio stores a Mac shortcut as the plain USB modifier
and Linux sees it as Super+E. The table holds one binding per control
(up to 4 entries); olanzi's tap/double/long gestures, macros, layers and
profiles are host-side, the table being only the firmware's fallback.

How agentallyd uses the table (2026-12-09): read once the key unit is online
(all six slots, retried with the presence poll), never written. Vendor
events are routed by index, so the table does not affect bindings. After an
idle handoff the wake press arrives on interface 2; a report whose content
matches exactly one control's binding (a combo may take two reports) is
emitted as that control's press, released by the native all-up report, a
later vendor release, or after 60 s. Shared codes (four controls on
`02 01` here) only wake. agentallyd also EVIOCGRABs interface 2's evdev
nodes so the desktop never sees these presses. Verified 2026-12-09: after a
30 s handoff a top-key hold (Super/Cmd+E) was recognised ("wake press is
Key1") and started push-to-talk, transcribed and delivered; a middle-key
press (`02 01`, shared) only woke the unit. OPEN: whether a press held
across the resume ends with a native or a vendor release; whether vendor
events still arrive for slots bound to mouse codes (we only had keyboard
bindings).

**CONFLICT**: the plan's "factory" row (confirm = Enter, knob = wheel) is from
vibekey-driver; olanzi measured arrows/Backspace on fw 4.4.2. Our unit was
reconfigured in Ulanzi Studio: slot 0 by the user (Cmd+E on macOS, above);
where the `02 01` on slots 1, 3, 4 and 5 came from is not known. Back up this table
before any write (`fixtures/2026-12-08-readonly-queries.txt` has it via
`halokey keys`).

## 6. Lighting (`01 0b 88`)

GET reply layout (OURS matches halokey's parser):

| Offset | Field | Our value |
| --- | --- | --- |
| 4 | ? (`00`) | 0 |
| 5 | ? (`00`) | 0 |
| 6 | global mode: 0 all off, 1 all on, 2 work | 2 |
| 7 | all-on brightness (0-20) | 7 |
| 8+5i | light i work type: 0 off, 1 solid, 2 breathing | 2, 2, 2, 1 |
| 9+5i | work time: Active-mode display time after a write; 255 = stays lit (OURS) | 10 |
| 10+5i | breathing level: the period, higher is slower; 0 to 5 breathe in 0.47, 0.67, 1.27, 2.3, 3.3 and 4.3 s, 6 does not breathe, higher writes read back as 6 (OURS, 2026-12-12, camera; mask `10` writes it) | 2 |
| 11+5i | breathing brightness | 7 |
| 12+5i | solid brightness | 7 |

Lights: 0 = key 1, 1 = key 2, 2 = key 3, 3 = knob (halokey).

SET: `01 0b 88 04 <fieldMask> <light> …` with the value at the GET offset;
mask `01` mode, `02` all-on brightness, `04` type, `08` work time, `10`
breathing level, `20` breathing brightness, `40` solid brightness (STATIC
vibekey-lite; OTHERS halokey for type on all four lights).

Studio labels the global modes "Always Off" (0), "Always On" (1) and
"Active" (2, called Work Mode in its help text) (OURS, Studio 3.4.16 UI).

### Agent-state lighting as Ulanzi Studio does it (OURS, 2026-12-08)

Captured on macOS with Studio 3.4.16 and "Agent Sync" enabled, by feeding its
hook binary one synthetic event per state while `tools/au05cap_mac.py` logged
the device's acknowledgements and polled the lighting record
(`fixtures/2026-12-08-studio-states-*.jsonl`), cross-checked against Studio's
decoded log (`tools/xlog_decode.py`).

- Hook path: Claude Code hook → `ustudio-cli-hook --agent claude-code --event
  <E>` → Studio over localhost. `mappings.js` reduces events to eight states:
  SessionStart → idle, UserPromptSubmit → thinking, Pre/PostToolUse and
  Subagent* → working, PostToolUseFailure/StopFailure → error, Stop →
  attention, Notification/PermissionRequest → notification, PreCompact →
  sweeping (SessionEnd → sleeping for other agents).
- Enabling Agent Sync sets hooks mode `01 0b 89 04 01` (Studio log
  `onSetDeviceHooksMode status: 1`). A GET afterwards still returned an empty
  payload, so the GET reply layout for `0x89` is OPEN.
- Device side: on **every** hook event Studio
  (`UlanziDeck::updateIndicatorLightByState`) sends exactly three writes,
  `01 0b 88 04 04 <led> …` (mask `04` = work type) for LEDs 1, 2, 3, each
  acknowledged `81 0b 88 14 04 <led> …` with the written value echoed at
  `8 + 5*led`. LED 0 (key 1) is never touched.
- The only input is whether any session in Studio's per-device queue is in
  `notification`: if yes, LEDs 1 and 2 = breathing (2); otherwise LEDs 1 and 2
  = off (0). LED 3 (knob) = solid (1) in all states. thinking, working, error,
  attention, sweeping and sleeping are indistinguishable on the AU05.
- No other command is sent: no colour, no state opcode. The firmware has no
  notion of agent state; Work Mode lighting is entirely host-driven through
  the per-LED fields above, so a host can do more than Studio (per-LED type,
  brightness, breathing level, work time on all four LEDs).
- Studio writes the record on every tool call. The record survives a power
  cycle, and a write is saved about 1 to 2 seconds after it is made, not
  when the unit is switched off (OURS, below).

### Lighting writes are saved within seconds (OURS, 2026-12-12)

The key unit keeps the lighting record across a power cycle (key unit
switched off for about 5 seconds and on again, receiver left plugged in).
Tested with agentallyd stopped and a throwaway program that wrote only key
1's breathing level (mask `10`, light 0; key 1 does not show in Active
mode) and read the record back after each write. In native mode the unit
sends no acknowledgement for the write, but the read-back shows it.

| Run | Writes | Read after power-on |
| --- | --- | --- |
| 1 | level 5, then about 75 s until switched off | 5 |
| 2 | 0 to 5 in turn once a second; 4 read back at 16.6 s, 5 sent at 17.6 s without a read-back, offline at 19.4 s | 5 (also run 1's value, so ambiguous) |
| 3 | 0 to 4 in turn once a second; 0 at 26.0 s, 1 at 27.0 s (read back), 2 sent at 28.0 s without a read-back, offline at 29.9 s | 0 |

Run 3 decides it. The 1 was in effect (it read back) yet was lost, so the
unit does not save when switched off. The 0, written about 2 s before power
went, was kept, so writes are saved a second or two after they are made.
Writes kept coming every second and one was still saved, so saving does not
wait for writes to stop. Whether writes less than the save delay apart
share one save is OPEN, as are the flash's endurance and whether the
firmware spreads its saves over the flash.

So most lighting changes probably cost one flash write. agentallyd's
several frames for one change arrive within a fraction of a second and
probably share a save. On 2026-12-12, a day with LED tests, agentallyd
changed the lights 173 times in 5.2 hours, about 33 an hour. Replaying that
log, holding back working, done and idle until they had lasted 2 seconds
would have cut it by a quarter (130); 5 seconds by a third (117). Nearly
all of the gain is 22 changes that lasted under a second (working → done →
working between tool calls), which the unit may already merge. Not done:
the lights would lag for a gain that may be small, and Studio writes more
often still. If a unit ever starts losing its record, this is where to look.

- Visually confirmed (2026-12-08, `fixtures/2026-12-08-studio-contrast-*`,
  idle/notification alternating every 15 s): keys 2 and 3 breathe on
  notification and go dark on idle; key 1 keeps breathing, knob stays solid.

**Stuck lights.** Before that run the unit showed no light at all, even in
Always On at brightness 20, while the record read back mode 1 / brightness 20
and every write was acknowledged. Unplugging the USB-C cable and power-cycling
the key unit fixed it; re-plugging the cable did not turn the lights off, so it
is not a charging behaviour. The read-back cannot detect this state. Possibly
related to the firmware update Studio applied on 2026-12-01. Remedy:
power-cycle the key unit.

**Work time and host-online in Active mode** (OURS, 2026-12-08, by eye while
writing from Linux):

- Each LED shows its effect for its own work time after a write to that LED,
  then goes dark; the record still reads back the effect. Work time 10 lasted
  "a few seconds". Re-writing the same type to one LED relit only that LED.
- The firmware relights an LED only on an **effect write** (mask `04`). A
  work-time write alone (mask `08`) leaves a dimmed LED dark, and after a
  key-unit power cycle every LED stays dark until its effect is written,
  even though the record already holds it (2026-12-09). agentallyd rewrites
  the effect after any work-time change on a lit LED, and rewrites all lit
  LEDs once whenever the key unit comes online or vendor mode resumes.
- LED 0 (key 1) ignores effect writes from the host while the heartbeat
  runs: never lit for solid or breathing at work time 10 or 255 (OURS,
  2026-12-09). It breathed under Studio from its stored record.
  Hooks mode 1 (`01 0b 89 04 01`, Studio's Agent Sync) does not change
  that: with it set, key 1 stayed dark for solid and breathing (OURS,
  2026-12-09). Write ack is `81 0b 89 10 <value>`; the GET still replies
  empty. Restored to 0 afterwards.
  Neither does the AI-button setting (`01 06 21 04 <v>`, olanzi's
  "set AI button function + index"): values 1 and 2 were acknowledged
  (`81 06 21 14 <v>`), the GET still replies empty, and key 1 stayed dark
  for solid. Restored to 0 (OURS, 2026-12-09).
  Nor does the mic switch (`01 01 2a 04 <v>`, olanzi "麦克风开关", mic switch): 1 was
  acknowledged (`81 01 2a 14 01`), the GET replies empty, key 1 stayed dark;
  restored to 0 and the USB mic still captured. Read-only on the same day:
  `06 37` mic support = `01`, `06 39` LED-effect support = empty, `06 11`
  LED effect = `06 01 b0 04`, `06 24` ("麦克风UI闪烁", mic UI blink) gave no
  reply. Mic UI blink is the remaining untested idea for key 1.
- **Key 1 lights in Always On, but only together with the rest** (OURS,
  2026-12-09, by eye). Studio's "Always On" is the single write
  `01 0b 88 04 01 00 01 …` (mask `01`, mode 1; ack `81 0b 88 14 01 00 01`)
  and lights all four LEDs solid, key 1 included, so the LED itself works.
  In that mode per-LED effects are stored but ignored: with keys 2, 3 and the
  knob set to off, key 2 then set to breathing, and key 1 set to off, all
  four stayed solid. Repeated one step at a time with the user confirming
  each, same result. Control back in Active mode: keys 1 and 2 both set to
  solid and rewritten every 2 s lit key 2 only. Key 1 therefore cannot show a state of its own by any
  command we know, and agentallyd leaves it alone. Under Studio with Agent Sync
  off, key 1 stayed dark in Active mode, tapped or held, and Studio sent no
  lighting command for the press
  (`fixtures/2026-12-09-studio-key1-mac.jsonl`; frames with serial numbers
  and device ids removed).
- **Studio rewrites the key table on connect** (OURS, same capture): six acks
  `81 06 50 14 <slot> …`, one per slot, within a second of connecting. The
  values matched what was already stored.
- **Stuck lights again** (2026-12-09): after the USB hub carrying the
  receiver lost power overnight (key unit on battery), no LED lit at all
  although writes were acknowledged and read back correctly. Power-cycling
  the key unit fixed it, as on 2026-12-08.
- **And again** (2026-12-10): worked until 22:31 the evening before, noticed
  dark in the evening after the receiver had been without power for hours (see
  the test plan below); power-cycling fixed it. While stuck, the record read mode 2, knob
  breathing, work time 255, brightness 7: all correct.
- **A fourth time** (2026-12-13, morning): dark after a night with the
  receiver powered on the Mac mini and the key unit on the cable. No
  fix-lights step helped; power-cycling with the cable unplugged fixed it.
  With the cable in, the switch did not turn the unit off (details in the
  test plan below).
- **A fifth time** (2026-12-16, morning): dark after a night handed back on
  the Mac mini, and this time a camera watch every 5 minutes timed it: lit
  through the handback, dark within 7 minutes of the KVM switch to the
  MacBook Pro. No fix-lights step helped; power-cycling with the cable
  unplugged fixed it (history in the test plan below).
- Work time 255 keeps the LED lit: keys 3 and knob at 255 kept breathing
  while key 2 at 10 went dark. agentallyd uses 255 on lit LEDs while an agent
  is active and the user's own value otherwise, restoring it on exit.
- With host-online `00` (after our idle handoff) a type write is acknowledged
  but not shown: key 2 set to breathing stayed dark, and the record's solid
  key 2 was not shown either. Only the knob stayed lit. agentallyd therefore
  never hands back while an agent is active.

LED colour: light amber on all four lights, fixed (observed 2026-12-08; no
source shows a colour setting). States can only differ by which lights are
on and by effect (off, solid, breathing), brightness and timing.

### Stuck lights: test plan

First hypothesis: the lights stay off after the key unit wakes from deep sleep
(sleep delay `01 01 42`, 3600 s on our unit), until it restarts. Not supported
by the rounds below; the cause is OPEN.

1. Reproduce. Either overnight as it happened before, or faster with the sleep
   delay set to a few minutes (restore 3600 afterwards) and agentallyd stopped,
   once with the receiver powered and once without. Start with the receiver
   away: on 2026-12-09 the unit was left handed back for 2.6 hours (16:06 to
   18:42) with the receiver connected here, and the lights worked that evening.
   Refuted if the unit slept and the lights work after waking.
2. While stuck, before any power cycle: save the replies to all read-only
   queries of section 4 and compare them with a healthy unit
   (`fixtures/2026-12-10-lights-healthy-queries.txt`).
3. Try one recovery at a time and look at the unit after each: lighting mode
   2 → 0 → 2; host-online 0 → 3; another sleep and wake; reboot `01 01 0c 00`
   (known from vibekey-elements, not used by us yet).
4. agentallyd sends whatever works by itself when the unit comes back from a
   sleep. Repeat step 1 several times to confirm.

Steps 2 and 3 are `agentally fix-lights` (0.2.5): snapshot (the baseline's
queries), rewrite (every lit LED's effect again), mode cycle (lighting mode 0
for 1.5 s, then the record's mode and a rewrite), online cycle (host-online
`00`, 1.5 s, `03`, rewrite), restart (`01 01 0c 00`). All were tried on a
healthy unit on 2026-12-11: every write acknowledged, lights lit afterwards
(camera). The restart is acknowledged with `81 01 0c 10` but nothing restarts:
the knob stayed lit throughout and the unit never went offline.
First run on a stuck unit, 2026-12-13: none of the five brought the lights
back (camera after each step, the listening pattern set: 0 to 10 amber
pixels, against about 1000 on the knob after the fix). The snapshot
matched the healthy baseline except for the battery, the per-LED
brightness and breathing level of the config's working state, and the
noise-reduction parameters changed on 2026-12-12
(`fixtures/2026-12-13-fix-lights-stuck.txt`).

Results so far (2026-12-10 to 2026-12-12):

| Round | Cable | Receiver | Sleep delay | Outcome |
| --- | --- | --- | --- | --- |
| 1 | in, charging | connected, agentallyd stopped from 21:34 to 22:11 | 180 s | never went offline (checked to 21:53, 9 minutes of it without sending anything; not in standby by `01 01 0d`); lights worked |
| 2 | out, on battery | unplugged 22:12 to 22:33 | 180 s | slept (offline until a key press, `0b 0b 01`); all lights worked after waking |
| 3 | in, charging | moved to the Mac mini 22:51 (agentallyd 0.2.4, handed back after 300 s idle) | 3600 s | 7 hours, watched by camera every 5 minutes: the knob never went dark; at 06:00 bottom, middle and knob lit on command; back on ser9max (agentallyd 0.2.2) 08:28, all three lit again |

So a deep sleep does not cause it by itself, with or without the receiver (one
round each), and neither does a night with an idle host (round 3).

Current hypothesis (2026-12-11): the lights die when the receiver has been
without power for hours. Both cases with a known history had that, and no round
so far did:

| Case | Receiver without power | Key unit |
| --- | --- | --- |
| 2026-12-09, noticed in the morning | 23:25 to 09:04 (USB hub off) | on battery |
| 2026-12-10, noticed in the evening | about 10:15 to 15:00 (MacBook Pro undocked) | on the cable, from a charger that is always on (U) |
| round 2, lights fine | 22:12 to 22:33 | on battery |
| round 3, lights fine | never | on the cable |
| round 4, lights fine | 08:40 to 14:21 | on the cable |
| round 5, lights fine | 14:53 to 09:44 the next day | on battery |
| 2026-12-13, noticed in the morning | never | on the cable |
| 2026-12-16, noticed in the morning | only during KVM switches | 100 %, charging flag off |

Round 4 (2026-12-11): receiver unplugged 08:40 to 14:21 (5 h 41 min), the
key unit on the cable, sleep delay 3600 s. The lights went dark within 90 s of
the receiver leaving and stayed dark. After the return the knob lit by itself,
bottom and middle lit on command (checked in pictures), and all read-only
queries matched the healthy baseline except the battery and the knob's current
effect. So hours without receiver power on the cable do not cause it, at least
not every time. Left: the same on battery (the 2026-12-09 case).

Round 5 (2026-12-11 to 2026-12-12): receiver and charging cable unplugged
14:53 to 09:44 (18 h 51 min), the key unit on battery, sleep delay 3600 s.
Dark within 90 s. The receiver went back in first, the cable after it (U). On
return the unit was offline; 15 s later a native report
arrived (cause not recorded: a touch, or the cable going back in) and it came
online. The knob lit at once; `listening` lit
bottom, middle and knob (pictures, checked by eye and by warm-pixel counts at
the key bases). No fix-lights step was needed. Battery still read 100 %,
4192 mV. So the 2026-12-09 conditions, repeated for longer, did not reproduce
it either. Hours without receiver power is no longer a sufficient cause; it
may still be needed, together with something not yet found (what the KVM
switch or the other hosts sent, the unit's state when the receiver left).

The 2026-12-13 case rules it out as needed: the receiver had power all
night. What it shares with the 2026-12-10 case is hours handed back on the
Mac mini (host-online `00` after its idle timeout) followed by a KVM switch
to ser9max. Round 3 came close but not all the way: at 06:00 it lit the
keys through the Mac mini's daemon (0.2.4), which took control again and
ended the handback after 7 hours, 2.5 hours before the receiver went back
to ser9max. Next hypothesis to test: a long handback on one host, not
interrupted, then a KVM switch, with the Mac mini on agentally 0.3.x.
Watched from 2026-12-13 by camera only; ser9max sends nothing while the
receiver is away, and the Mac mini's daemon polls as it always does.
Result: not reproduced. Handed back on the Mac mini (0.3.x) from 22:21
until the KVM switch to ser9max at 08:50 the next morning (10 hours); the
knob read about 600 to 700 warm pixels in each of 113 rounds overnight, and
the lights worked after the switch.

The 2026-12-16 case narrows the moment down. A camera watch (every 5
minutes, from then on) saw the knob lit for the whole 8.6-hour handback on
the Mac mini, last at 08:33, and dark from 08:43 on; the KVM switch to the
MacBook Pro came at 08:36:09. The MacBook Pro set the idle pattern (knob
solid, normal brightness) at 08:40:19 and handed back at 08:45:19, the
same state that had stayed lit all night on the Mac mini, yet the camera
found the knob dark in every round until 11:55. So a long handback does
not darken the lights by itself; they died at or just after the switch
that ended it. The same day, twelve switches between ser9max and the Mac
mini, 35 to 85 s on each (so neither host handed back), all came back lit
(camera, 15 s after each arrival). Next to test: a switch after a handback
of 30 minutes or more, repeated, with the camera on each arrival.

Standby and sleep in the 2026-12-13 case. The Mac mini's log has no state
notice at all from the handback at 01:28:52 to the receiver leaving at
10:14:34, although a handed-back agentallyd keeps reading the vendor
channel and logs every `0x0b` and `0x0d` notice. A handed-back host is not
silent: it still sends the presence query every 5 s and reads the battery
and the lighting record every 60 s (about 6300 and 525 of each that
night). The unit was also online the moment ser9max opened the receiver,
with no key press, where a slept unit stays offline until one (round 2).
So it did not deep-sleep. No host has ever logged a `0x0d` notice, so its
absence said nothing about standby until this test:

Standby test (2026-12-13, 10:50 to 11:00, on the cable, charging):
agentallyd stopped, which hands back (host-online `00`, no heartbeat), and
a passive capture for 9 minutes with the standby state queried at 0:20,
6:30 and 8:00 (6 min 10 s with nothing sent between the first two, past
the 300 s standby delay). Every reply was `81 01 0d 11`, as when driven;
the unit sent nothing by itself, no notice and no battery broadcast; the
knob stayed lit with the firmware's own solid effect (camera, about 600
amber pixels each time). With round 1, this says the unit on the cable
neither sleeps nor enters standby, so in the 2026-12-13 case the LEDs died
without either. The reply in standby has never been seen, so the query
alone does not prove it; the lit knob and the silence do.

Firmware behaviour seen in round 2: when the link is lost the unit breathes the
knob by itself and goes dark within about a minute, whatever the host had set.
On the cable it goes dark as well (2026-12-11, dark 90 s after the receiver left).

Camera note: in daylight, bare metal near the knob is as bright as a lit LED;
judge lights by their amber colour, or by eye in the picture.

History of the 2026-12-10 case, from the ser9max log and the user's account
(marked U):

- 22:31 the evening before: the KVM switch moved the receiver to a Mac mini,
  whose agentallyd 0.2.1 handed control back after 300 s idle.
- 09:01 to 10:05: on ser9max; handed back at 09:06. Whether the lights worked
  in this hour is not known.
- 10:05: to a MacBook Pro without agentally; undocked about 10:15 (U), docked
  again about 15:00 (U).
- 18:48: back on ser9max; the user noticed that all lights were off (U).

History of the 2026-12-13 case, from the ser9max and Mac mini logs and the
camera. The key unit was on its cable all night (U), and both hosts stay
on, so the receiver never lost power.

- 22:10 the evening before: KVM to the Mac mini (agentally 0.3.14); handed
  back at 22:15.
- 00:21: KVM to ser9max; agentallyd upgraded to 0.3.15 at 00:22 (stopped,
  restored the original effects and handed back, then started and took
  control again). In use until 01:23 with agents working; whether the
  lights showed is not known.
- 01:23: KVM to the Mac mini; handed back at 01:28 after 300 s idle, and
  stayed handed back until 10:14 (8 h 46 min).
- 10:14: KVM to ser9max. The receiver reported the unit online, the battery
  read 100 % charging, heartbeats echoed, and a key-1 tap arrived as vendor
  events, but no LED lit: the user saw it dark, and the camera found no
  amber on the knob at brightness 20 (waiting) or in the listening pattern.
- 10:20: `agentally fix-lights`, all five steps, still dark.
- 10:25 and 10:27: the user power-cycled the unit with the cable in. Neither
  time did the receiver report it offline (no `state notice 0x0b`), and it
  went on answering queries, so it never turned off. The two cycles that
  fixed it before logged `0x0b = 0`, then `1` about 13 s later (2026-12-09
  09:29, 2026-12-10 21:26).
- 10:28:11: cable unplugged, switched off: `0x0b = 0`. On again at
  10:28:36: `0x0b = 1`, and the knob lit at once (camera, waiting pattern).

History of the 2026-12-16 case, from the ser9max, Mac mini and MacBook Pro
logs (all agentally 0.3.20) and the camera watch:

- 23:54:18 the evening before: KVM to the Mac mini; handed back at
  23:59:18 after 300 s idle. The knob stayed lit all night: warm pixels
  in every round until daylight washed that test out (in the dark the lit
  ring reads near white), and an orange tint in every morning frame to
  08:33.
- 08:33: last round with the knob lit.
- 08:36:09: KVM to the MacBook Pro. It opened the receiver at 08:36:11,
  lost it after one second (read timeout), opened it again at 08:36:13
  and logged `state notice 0x0b = 1` at 08:36:14. Working pattern from
  08:38:14, idle (knob solid) from 08:40:19, handed back at 08:45:19.
- 08:43 to 11:48: the knob dark in every round.
- 11:50:09: a key-1 press on the MacBook Pro resumed vendor mode
  (listening, then idle). 11:50:27: KVM to ser9max, opened at 11:50:32.
  The user saw the lights dark.
- 11:55: the camera found nothing for the done pattern (key 2 and knob
  solid). 11:56: `agentally fix-lights`, all five steps, still dark on
  camera; the snapshot matched the 2026-12-13 one apart from the battery
  and the record holding the done pattern
  (`fixtures/2026-12-16-fix-lights-stuck.txt`).
- 11:58:16: cable unplugged, switched off: `0x0b = 0`; on at 11:58:23:
  `0x0b = 1`. The lights followed the daemon again (the user, by eye).

Camera note for daylight: a lit LED can read as few warm pixels as a dark
one (the knob solid at 08:33 read 5 to 74, against a threshold of 150);
an orange-tint count (red > 120, red − blue > 30, red − green > 8) read
about 1000 there and 0 for a dark knob.
The working pattern at brightness 3 shows in neither test in daylight (0
while visibly breathing), so a camera can judge it only after dark.

## 7. Host-online mode, heartbeat and key events

| Fact | Status |
| --- | --- |
| Heartbeat `06 01 23 00 01` + zeros; receiver echoes it verbatim ~1 ms later | OURS |
| Heartbeat alone (no host-online `01 01 10 00 03`) is enough to switch to vendor events | OURS |
| Native mode cannot distinguish knob direction on our unit: knob press, right and left are all bound to `0x01` and arrive as identical `03 00 00 01…` reports. Only duration separates them (turn pulse 3-5 ms, press ~300 ms). Vendor mode or distinct slot codes are required | OURS (`passA-knob`) |
| Host-online `01 01 10 00 03` on, `01 01 10 00 00` off | OTHERS (halokey, vibekey-lite) |
| Without heartbeat: no `8b 10` events at all; controls produce only native if 2 reports from the slot table | OURS (`fixtures/2026-12-08-passA-no-heartbeat.jsonl`) |
| With heartbeat running: if 2 goes silent and controls arrive as `8b 10 <action> <state> <index>` | OURS (`fixtures/2026-12-08-passB-heartbeat.jsonl`) |
| Index 0..3 send press and release; 4/5 (knob right/left) send one `state=1` frame per step, no release | OURS |
| Frames per felt detent | **CONFLICT**: halokey saw ~2 per detent; ours gave exactly 1 per click (3 clicks → 3 frames each way) |
| Key events carry no timing; a 2.4 s hold arrived as press at 26.46 s, release at 28.87 s, so hold/double-tap gestures must be timed on the host | OURS |
| Action byte per index: 0 `6f`, 1 `70`, 2 `71`, 3 `6e`, 4 `72`, 5 `73` | OURS |
| Release frame for index 0 is `8b 10 6f 00 00`, i.e. index byte 0 | OURS |
| Firmware falls back to native output after heartbeat loss (watchdog) | OTHERS (one observation, vibekey-lite) |
| Heartbeat keeps the key unit out of standby (battery drain); hosts should send online `00` after idle | OTHERS |
| Hooks mode `0x89` does not gate key events | OTHERS (vibekey-lite) |

## 8. Notices (`cmd 0x0B`, subtype at offset 1)

| Subtype | Meaning | Status |
| --- | --- | --- |
| `0x10` | key event (section 7) | OTHERS |
| `0x7B` | battery broadcast `0b 7b <mV u16le> <b4> <pct> <b6> 01`, sent with or without heartbeat at irregular intervals (1.7-10 s) | OURS: mV rose 4089 → 4165 while on USB charge. b4 was `08` then `18` on charge (halokey saw `00` on battery): bit 4 or bit 3 is a candidate charging flag (OPEN). b6 fell steadily `df → cb` over ~10 min (OPEN: counter or temperature?) |
| `0x0D` | standby state, byte 2 | OTHERS (vibekey-elements). Never seen by us: none on any host through 2026-12-13, and none in 9 minutes handed back on the cable (section 6, standby test) |
| `0x0B` | active state, byte 2 bit 0 | OTHERS (vibekey-elements). OURS: `0` when the key unit is switched off, `1` when it is switched on (7 to 25 s later). Also `1` right after the receiver arrives on a Mac, without a power cycle: 3 of the 47 receiver opens in the Mac mini's logs (2026-12-12 18:43, 2026-12-13 20:02, 2026-12-16 12:56) and on the MacBook Pro on 2026-12-16 at 08:36; never on ser9max. The lights died after the 08:36 one and worked after the 12:56 one, so the notice alone does not mark a stuck unit |
| `0xF0` | key unit power-on | OTHERS (vibekey-elements) |

## 9. Settings writes (`agentally device`, OURS 2026-12-12, fw 4.6.3)

Each was written through `agentally device set`, read back, and set back.
None of these writes is acknowledged in a way we rely on; agentallyd checks
each by reading it back.

| Write | Frame | Result |
| --- | --- | --- |
| Sleep delay | `01 01 42 02 <u32le s>` | 3600 → 7200 → 3600 read back; 180 s made the unit sleep in the stuck-lights rounds 1 and 2 |
| Standby delay | `01 01 2c 02 <u32le s>` | 300 → 600 → 300 read back |
| Noise reduction | `01 01 90 04 <level> <low u16le> <high u16le>` | level 0 → 1 → 0 read back. On: Studio's parameters 1600 / 1000. Off: the parameters read before are kept. Measured on the USB mic, room noise only: RMS about 7 off, about 1 on (16 dB less), 7 again off |
| Lighting mode | `01 0b 88 04 01 00 <mode> …` | Active → On (all four solid, key 1 included) → Off (all dark) → Active (agentallyd relit the agent state) |
| Brightness | `01 0b 88 04 <02, 20, 40> <led> …` | Overall brightness (mask 2) plus every LED's breathing (0x20) and solid (0x40) brightness. Camera, amber pixels: breathing knob peak 10468 at 7, 12428 at 20, 3395 at 2; solid middle key 945 at 7, 5047 at 20, 0 at 2. So the per-LED values set what Active mode shows |

Not offered:
- **Mic switch** `01 01 2a`: acknowledged but has no effect (section 6, and halokey on 4.4.2).
- **Firmware, image, key table writes**: see below.

### Writes known but not yet exercised by us

| Write | Frame | Notes |
| --- | --- | --- |
| Hooks mode | `01 0b 89 04 <0/1>` | exercised 2026-12-09: acked `81 0b 89 10 <v>`, no visible effect on key 1; restored to 0 |
| Reboot | `01 01 0c 00` | vibekey-elements |
| Firmware (`0x1E`/`0x1F`), image (`0x15`) | - | never send |
