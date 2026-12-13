# Making the repo public

**Public since 2026-12-12**, with the session links and the old vibekey
releases kept, the curl installer merged and topics added. Tested without a
GitHub login: the one-liner script, the latest-release API, a release
download with its checksum, and `agentally update --check`.

**Decided 2026-12-09:** publish the TEA key with the README notice (option A
below), MIT for the whole repo, commit author on the GitHub `noreply`
address; session links, hostname and serial kept. **2026-12-12:** renamed to
Agentally (0.3.0) so the name does not use Ulanzi's "Vibe Key" trademark;
repository `jacob-huang/agentally` (the old address redirects).

Nothing here is legal advice.

## Checklist (2026-12-12)

| Item | State |
| --- | --- |
| Name free of the Vibe Key trademark | Done in 0.3.0; "vibekey" is left only in upgrade code, other projects' names and quoted transcripts |
| `LICENSE` (MIT), `license` in every crate | Done |
| halokey attribution (`THIRD_PARTY_NOTICES.md`) | Done |
| README notice: unofficial, trademarks, the key, firmware 4.6.3 | Done ([Licence and notices](../README.md#licence-and-notices)) |
| Commit author and committer | All on the `noreply` address; `user.email` set to it |
| Personal email, home paths, private addresses, tokens, keys | None in the tree or anywhere in the history (searched 2026-12-12) |
| GitHub Actions secrets | None used |
| Vendor code, binaries, Studio logs | None committed (`refs/`, `build/` ignored) |
| Screenshots | `docs/screenshots/`, named `[operating-system]-[desktop].png`; example sessions only (`--demo`); the Mac one has other apps' icons blacked out, the tray one its clock painted over |
| Install without `gh` | Done: the one-liner uses curl |

## Switching

1. Merge branch `public` into `main` and push. It changes the one-line
   installer from `gh api …` to
   `curl -fsSL https://raw.githubusercontent.com/jacob-huang/agentally/main/install.sh | sh`
   in the README, `install.sh` and `agentally update`'s messages. The
   installer and `agentally update` already try the public API first and fall
   back to `gh` only when it fails, so installed machines need nothing.
2. GitHub: Settings > General > Danger Zone > Change visibility > Public.
3. Check from a machine without `gh` login: the one-liner, and
   `agentally update --check`.
4. Optional: topics (`ulanzi`, `au05`, `claude-code`, `codex`, `gnome-shell-extension`,
   `rust`, `voice-input`, `whisper`), and turning off Projects (unused).

## Stays visible once public

- **Releases before 0.3.0** are named `vibekey` (tags `v0.1.0` to `v0.2.11`,
  assets `vibekey_*.deb`). Kept as history; deleting them only breaks the
  0.2.x machines' update check further.
- **Session links.** 63 commit messages end with a `Claude-Session:` link.
  They need your login to open but show that sessions exist. Kept (decision
  2026-12-09); removing them would need a history rewrite before the switch.
- **Hostname** `ser9max` in the docs, as the test machine.
- **Device serial** `202609081030` in `docs/PROTOCOL.md` and two descriptor
  dumps. It looks like a build
  timestamp; it identifies only this unit.

## The TEA key (decided: option A)

The vendor protocol encrypts frames with TEA under one fixed 16-byte key taken
from Ulanzi's host software, the same for every unit. It is in
`crates/agentally-proto/src/tea.rs` (from halokey) and `tools/au05cap.py`, and
in the history since the Phase 0 commit. Seven of the ten reference projects
carry it in their source (au05ctl, halokey, olanzi, vibekey-lite,
vibekey-elements, vibekey-driver, openvibe-vibekey-mac); au05ctl's README
gives the reasoning: a protocol constant needed for interoperability, no
Ulanzi code included, rights holders can open an issue.

| Option | What it takes | Cost |
| --- | --- | --- |
| **A. Publish it as a protocol constant** (chosen) | An au05ctl-style notice in the README | None; matches most of the community |
| B. Keep it out | Load it at runtime from a file or variable, document how to find it, rewrite the history | Install no longer works out of the box |
