#!/bin/sh
# Build and install vibekey for the current user on macOS:
#   packaging/macos/install.sh [--no-hooks]
#
# ~/Applications/Vibekey.app (daemon and CLI), a login agent, the `vibekey`
# command in ~/.local/bin, and the Claude Code hooks if ~/.claude exists.
# Safe to run again. Asks you to quit Ulanzi Studio if it is running: both
# want the receiver.
set -eu
[ "$(id -u)" -ne 0 ] || { echo "run as your own user, not root" >&2; exit 1; }
hooks=1
[ "${1:-}" = --no-hooks ] && hooks=0
here=$(cd "$(dirname "$0")" && pwd)
label=io.github.jacob-huang.vibekey
app="$HOME/Applications/Vibekey.app"
log="$HOME/Library/Logs/vibekey/vibekeyd.log"
agent="$HOME/Library/LaunchAgents/$label.plist"
domain="gui/$(id -u)"

while pgrep -xq UlanziDeck && [ -t 0 ]; do
    printf 'Ulanzi Studio is running. Quit it, then press Return (Ctrl+C to stop): '
    read -r _
done

"$here/build-app.sh"

# Stop the running daemon first; it hands the keys and lights back.
if launchctl print "$domain/$label" >/dev/null 2>&1; then
    launchctl bootout "$domain/$label" || true
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        launchctl print "$domain/$label" >/dev/null 2>&1 || break
        sleep 1
    done
fi
mkdir -p "$HOME/Applications" "$(dirname "$log")" "$HOME/Library/LaunchAgents" "$HOME/.local/bin"
rm -rf "$app"
cp -R "$here/../../target/macos/Vibekey.app" "$app"
sed -e "s#@APP@#$app#" -e "s#@LOG@#$log#" "$here/agent.plist" > "$agent"
ln -sfn "$app/Contents/MacOS/vibekey" "$HOME/.local/bin/vibekey"
launchctl bootstrap "$domain" "$agent"
if [ "$hooks" = 1 ] && [ -d "$HOME/.claude" ]; then
    "$HOME/.local/bin/vibekey" hooks install
fi
pgrep -xq UlanziDeck && echo "note: Ulanzi Studio is running; vibekey waits until you quit it"
echo "installed; log: $log"
echo "Allow Vibekey when macOS asks: Accessibility (key actions; macOS 27 calls it"
echo "Device Control and Data Access) now, Microphone at the first dictation."
echo "Check with packaging/macos/check.sh"
