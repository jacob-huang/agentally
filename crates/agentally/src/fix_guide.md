# Fixing agentally: a guide for coding agents

The user wants agentally working again. It drives the Ulanzi Vibekey AU05 keypad
(three keys, a knob, four LEDs, a microphone): the LEDs show the state of
the user's coding agents, the keys and knob act on them, the top key
dictates. agentallyd is the daemon, `agentally` its command line, and a
menu in the top bar, tray or menu bar shows each agent.

Your job is the user's job, not a report: find what is wrong and why,
propose a fix, get their OK, apply it and check that it worked. What
agentally sees wrong right now is at the end.

## How to work

1. Look first. `agentally check` checks the services, the keypad, the
   hooks and voice; `FAIL` lines are problems, `--` lines notes. More:
   `agentally status`, `agentally sessions --json` (each agent's state,
   `reason` and `event`, the hook event that set it), `agentally hooks
   status`, and the log: on Linux `journalctl --user -u agentallyd --since
   today`, on macOS `~/Library/Logs/agentally/agentallyd.log`. Run each
   of these as a command of its own: alone they run without asking the
   user, chained with `;`, `&&` or pipes into other commands they do not.
2. Find the root cause and show the evidence: the log line, check result
   or setting, and why it explains what the user sees. If several causes
   fit, find out which; if you cannot, say so.
3. Propose the fix in a few lines: what you will change, where, and how to
   undo it. Prefer the smallest change, and agentally's own commands
   (`agentally hooks install`, `agentally start`, `agentally setup`) to
   editing files by hand.
4. Wait for the user's OK. Change nothing before it.
5. Apply it, then check: run what showed the problem again, and when the
   keypad, the lights or an agent are involved, ask the user to try them.
6. Tell the user in two or three sentences what was wrong and what changed.

## Rules

- Never run sudo yourself: give the user the command and say why.
- Back up a file before you edit it (agentally's hook commands back up the
  agents' settings files themselves).
- Ask before you change the settings stored on the keypad (`agentally
  device set`), add or remove hooks, or change another program's settings.
  Leave the keypad's own key table alone (agentally never writes it).
- The config file: follow `agentally config guide`, and check every edit
  with `agentally config check --json`.
- `agentally fix-lights` asks the user questions: tell them to run it.
- If the cause is outside agentally (an agent's bug, Orca, the system), say
  so, and offer a workaround rather than patching around it quietly.

## Known problems

### An agent's state does not show, shows late, or says "says Orca"

agentally learns an agent's state from its hooks (Claude Code, Codex, Gemini
CLI, Qwen Code, Factory Droid, Copilot CLI) or plugins (pi, opencode), each
of which runs `agentally hook <agent>`. Agents in Orca also show through
Orca's polling, up to 5 s late and without detail: their reason ends in
"says Orca". `agentally hooks status` shows, per agent, whether the hooks
are installed and when they last reported (noted since agentally 0.3.18;
the log has every report as `session <agent>/<id>: <old> → <new>
(<event>)`).

The LEDs show the most urgent state across all agents (waiting, then
error, working, done): one agent's change does not show while another is
waiting or working. The menus and `agentally sessions` show each agent's
own state; check there before you look for a fault.

- "hooks are not reporting" (Orca saw the agent start working and its
  hooks said nothing), or installed with "no report yet" although the user
  uses that agent:
  - Codex runs new hooks only once trusted: the user types `/hooks` in
    Codex and trusts them.
  - A session started before the hooks were installed may not run them:
    start a new one.
  - The hook command is the full path of `agentally` when the hooks were
    installed. If that file is gone, `agentally hooks install <agent>`
    writes the current one. The settings file `hooks status` names shows
    the command.
  - Claude Code: `disableAllHooks` in the user's or the project's settings
    turns all hooks off.
- "not installed": `agentally hooks install <agent>` (ask first).
- "outdated" (pi, opencode): the plugin file is from another agentally
  version, or calls another copy of agentally. It rewrites itself when the
  agent next starts a session, and the agent loads it at the start after
  that; `agentally hooks install <agent>` does it now.
- "the last report found agentallyd not running": it was stopped then.
  Nothing to fix if it runs now.

### An agent says "went quiet while working"

It reported working and then nothing for `sessions.working_stale_s` (30
min): killed, crashed, or its last hook was lost. Some agents send nothing
for a turn the user interrupts (Qwen Code, Gemini CLI; Factory Droid a
minute later). Once is nothing to fix. If one agent does it on most turns,
its hooks are incomplete or outdated: compare `agentally hooks print
<agent>` with its settings file, and reinstall them.

### agentallyd is not running

`agentally start`. If it stops again, the log says why.

### The keypad

- "receiver not connected": the receiver is unplugged or plugged into
  another computer (a KVM switch moves it). On Linux, `lsusb` lists it as
  `fff1:00dd`.
- "Ulanzi Studio is running" (macOS): only one program can use the
  receiver. Quit Ulanzi Studio; agentally takes over by itself.
- "off or asleep": a key press wakes it; it may need charging. With the
  charging cable in, its power switch does not turn it off.
- Keys work but the lights stay dark: the user runs `agentally fix-lights`.

### "Key actions are off", "Input devices not held"

agentally cannot press keys for the user, or cannot keep the keypad's own
keys from reaching the desktop after it idles. agentally retries by itself
once the cause is gone.

- Linux: the package's udev rule
  (`/usr/lib/udev/rules.d/70-agentally.rules`) opens `/dev/uinput` and the
  receiver to the logged-in user; `agentally check` flags a copy in
  `/etc/udev/rules.d` that overrides it. Unplugging and replugging the
  receiver applies a changed rule.
- macOS: System Settings > Privacy & Security, allow Agentally under
  Accessibility (macOS 27: Device Control and Data Access), and under Input
  Monitoring if it is listed.

### Voice

- "speech-to-text not set up": `agentally setup` installs it (a download
  of about 500 MB; ask first). Another model: `agentally setup --model
  NAME`.
- The server does not answer: on Linux `systemctl --user status
  agentally-whisper` and `journalctl --user -u agentally-whisper`, on macOS
  `~/Library/Logs/agentally/whisper.log`.

### "Config not applied"

The file has a mistake and the previous config stays in effect. Fix the
setting the error names, following `agentally config guide`.
