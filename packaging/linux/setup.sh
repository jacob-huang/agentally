#!/bin/sh
# One-step install from a source checkout, for the current user:
#   packaging/linux/setup.sh [--no-voice] [--no-hooks] [--no-gnome]
#
# 1. udev rule (asks for your password with sudo, only if missing or changed)
# 2. build and install vibekeyd + vibekey to ~/.local/bin, start the user service
# 3. Claude Code hooks (agent state -> LEDs), if ~/.claude exists
# 4. GNOME Shell focus extension (per-application profiles), on GNOME
# 5. local speech-to-text (whisper.cpp + small.en), unless already set up
# 6. read-only checks
# Safe to run again: every step replaces or skips what is already there.
set -eu
voice=1 hooks=1 gnome=1
for a in "$@"; do
    case "$a" in
        --no-voice) voice=0 ;;
        --no-hooks) hooks=0 ;;
        --no-gnome) gnome=0 ;;
        -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
        *) echo "unknown option $a (see --help)" >&2; exit 2 ;;
    esac
done
[ "$(id -u)" -ne 0 ] || { echo "run as your desktop user, not root" >&2; exit 1; }
command -v cargo >/dev/null || { echo "needs Rust: sudo apt install cargo (or rustup)" >&2; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
step() { printf '\n== %s\n' "$1"; }

step "udev rule"
rule=/etc/udev/rules.d/70-vibekey.rules
if cmp -s "$here/70-vibekey.rules" "$rule"; then
    echo "$rule is current"
else
    sudo sh -c "install -m 0644 '$here/70-vibekey.rules' '$rule' \
        && udevadm control --reload-rules \
        && udevadm trigger --subsystem-match=hidraw --subsystem-match=input --action=change \
        && udevadm trigger --subsystem-match=misc --sysname-match=uinput --action=change \
        && udevadm settle"
    echo "installed $rule"
fi

step "daemon and CLI"
"$here/install.sh"

step "Claude Code hooks"
if [ "$hooks" = 1 ] && [ -d "$HOME/.claude" ]; then
    "$HOME/.local/bin/vibekey" hooks install
else
    echo "skipped"
fi

step "GNOME Shell focus extension"
if [ "$gnome" = 1 ] && command -v gnome-shell >/dev/null; then
    "$here/../gnome-shell/install.sh"
else
    echo "skipped"
fi

step "speech-to-text"
if [ "$voice" = 0 ]; then
    echo "skipped"
elif systemctl --user cat vibekey-whisper.service >/dev/null 2>&1; then
    echo "already set up (re-run packaging/linux/whisper-setup.sh to update)"
else
    "$here/whisper-setup.sh"
fi

step "checks"
"$here/check.sh"
