# Comparison with other AU05 projects

As of 2026-12-12, against agentally 0.2.7. Taken from each project's README and
releases; none of them was installed or run here, so "claims" marks what a
README says works but we could not check.

## agentally and HaloKey

| | **agentally** (0.2.7) | **[HaloKey](https://github.com/jiangzhuo/halokey)** (0.1.5) |
|---|---|---|
| Aim | Agent state and voice input for AI coding | General control centre: remap, radial menu, device settings |
| Tested on hardware | Linux (GNOME on Wayland), macOS (Apple silicon) | Linux only; its README says the macOS and Windows backends are compile-checked but untested |
| Packages | amd64 `.deb`, Apple-silicon `.app`, one-line installer | amd64 and arm64 `.deb`, macOS `.dmg` (Apple silicon and Intel), Windows NSIS and MSI |
| Interface | TOML file, reloaded live; CLI; GNOME top-bar and macOS menu bar indicator | Tauri tray app with a settings window and keymap editor; CLI |
| Agent state on the LEDs | Claude Code and Codex hooks, a pi extension, and Orca-polled agents, most urgent state across sessions | None |
| Voice input | Local whisper.cpp or any OpenAI-compatible endpoint; push-to-talk or hands-free; typed, pasted, or sent to the agent's Orca terminal | None |
| Gestures | Tap, double tap, hold; knob turns with and without the knob pressed | Single, double, long press |
| Layers | No | Yes (MO, TG, TO, OSL) |
| Per-application bindings | Yes, including GNOME on Wayland (Shell extension) and macOS | App switching on X11; on Wayland only for XWayland clients |
| Radial on-screen menu | No | Yes, with nested menus |
| Actions | Keys, macros, commands, mouse wheel | Keys, macros, mouse buttons, wheel, pointer movement; shell commands planned |
| Device settings (noise reduction, standby and sleep delays, LED brightness and mode) | Yes, `agentally device` (since 0.2.8); no mic switch, which the firmware ignores | Yes, mic switch included |
| Writes the on-device key table | Never; read-only by design | Yes (`set-key`, settings window) |
| Idle handoff so the unit can sleep | Yes | Yes |
| Receiver on a KVM switch | Yes: the computer that gets it takes over; the user's LED settings travel with the unit | No |
| Restores the user's LED settings on exit | Yes | No |
| Diagnostics | `agentally check`, `agentally fix-lights`, protocol notes with evidence per claim | `list`, `status`, `monitor` |
| API for other programs | JSON-lines socket with events | None |
| Updates | Daily check, asks first; downloads through `gh` (fails over SSH on a Mac) | Signed updater every 6 h, tray item and notification |
| Languages | English | English, Chinese, Japanese |
| Public | No (private repository) | Yes, MIT |

## Other projects

| Project | Platform | Notable |
|---|---|---|
| [olanzi](https://github.com/MrCroxx/olanzi) | macOS, Swift | VIA-style visual keymap, 4 layers, macro recorder; the protocol record HaloKey builds on |
| [Open VibeKey](https://github.com/palaemonboy/OpenVibeKey) | macOS | Homebrew cask, profiles, double-press knob to switch profiles, picks and locks the Mac's audio input |
| [vibed](https://github.com/ihavespoons/vibed) | macOS | Agent LED hooks for Claude Code, Codex, Gemini CLI, Cursor and Copilot CLI; firmware query and update; Herdr agent selection with the knob |
| [Typist](https://github.com/OmiroAI/ulanzi-vibekey) | Linux, macOS, Windows (Python) | Voice typing only; faster-whisper locally or a remote endpoint |
| [VibeKey Elements](https://github.com/patrick-fu/vibekey-elements) | macOS | Menu-bar dashboard, agent states on the LEDs, device settings |
| [OpenVibe Key](https://github.com/coopjz/open-vibekey) | Linux X11 | Web settings UI, presets for Claude Code and Codex, voice through fcitx5-vinput |
| [vibekey-driver](https://github.com/jimmibram/vibekey-driver) | Omarchy (Hyprland) | Bar panel drawn as the keypad with a live preview of each assignment |
| [VIBEKEY](https://github.com/noahnan-max/VIBEKEY-App) | macOS | Notarized builds, radial menu, AI-written configuration |

## What agentally adds

- **Agents and voice together.** Dictation goes to the agent that waits for
  you, and the knob moves to the next one; no other project links the two.
- **Several computers on one receiver** (KVM takeover, LED settings carried
  between hosts).
- **Wayland on Linux.** Per-application profiles and typing work on GNOME
  Wayland; most Linux tools need X11.
- **Leaves the device as found.** No key-table or firmware writes; LED
  settings restored on exit.
- **Evidence.** Protocol notes with the test behind each claim; the stuck-lights
  investigation and `fix-lights`.
- **Install and check.** One installer, per-user setup, and `agentally check`
  across services, keypad, key actions and voice.

## What agentally lacks, in suggested order

1. ~~Device settings~~: done in `agentally device`.
2. **Hooks for more agents:** Codex, pi, Gemini CLI, Qwen Code, Factory
   Droid, Copilot CLI and opencode done (`agentally hooks install <agent>`);
   Cursor, Kiro, Crush and others still only through Orca.
3. **Layers.**
4. **A GUI:** the GNOME top-bar and macOS menu bar indicators (state,
   battery, agents, click to an agent's terminal) are done; no settings
   window.
5. **Radial menu** (less natural here: the knob already selects agents).
6. **Platforms:** arm64 Linux and Intel Mac builds are cheap; Windows is large.
7. **Distribution:** private repository, so installs need a `gh` login.

Not worth copying: writing the key table and firmware updates (risk to the
device, excluded by design), audio-input locking (macOS does it).
