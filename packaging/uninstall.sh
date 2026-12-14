#!/bin/sh
# Remove agentally for the current user, and on Linux the package; run as
# `agentally uninstall`.
#   agentally uninstall [--all] [--yes]
#
#   --all   also delete your settings, logs, state and speech models
#   --yes   do not ask first
#
# In this order: the agent hooks (Claude Code, Codex, pi: only agentally's
# entries, with a backup of each file), the GNOME extension, the services
# (the keypad gets its own lights and keys back), on macOS the app, its
# login agents, links, signing keychain and permissions, and on Linux the
# package (asks for your password). Also what is left of the name vibekey.
set -eu
all=0 yes=0
while [ $# -gt 0 ]; do
    case "$1" in
        --all) all=1 ;;
        --yes|-y) yes=1 ;;
        -h|--help) sed -n '2,13p' "$0"; exit 0 ;;
        *) echo "unknown option $1 (see --help)" >&2; exit 2 ;;
    esac
    shift
done
[ "$(id -u)" -ne 0 ] || { echo "run as your own user, not root" >&2; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
mac=0
[ "$(uname -s)" = Darwin ] && mac=1
step() { printf '\n== %s\n' "$1"; }

config=${XDG_CONFIG_HOME:-$HOME/.config}
state=${XDG_STATE_HOME:-$HOME/.local/state}
data=${XDG_DATA_HOME:-$HOME/.local/share}
id=io.github.jacob-huang.agentally
old=io.github.jacob-huang.vibekey # before 0.3.0
if [ "$mac" = 1 ]; then
    app=$(cd "$here/../.." && pwd)
    agentally="$app/Contents/MacOS/agentally"
    logs="$HOME/Library/Logs/agentally"
    support="$HOME/Library/Application Support/agentally"
    keep="$config/agentally $state/agentally $data/agentally $logs"
else
    agentally=/usr/bin/agentally
    units="$HOME/.config/systemd/user"
    keep="$config/agentally $state/agentally $data/agentally"
fi

# What stays or goes with --all, with sizes.
sizes=$(for d in $keep; do [ -d "$d" ] && du -sh "$d" 2>/dev/null; done | sed 's/^/    /' || true)

echo "This removes agentally for $(id -un):"
echo "  - its hooks and plugins in your coding agents (other hooks stay)"
[ "$mac" = 1 ] || echo "  - the GNOME extension, and the agentallyd and speech-to-text services"
[ "$mac" = 0 ] || echo "  - Agentally.app, its login agents, links, signing keychain and permissions"
[ "$mac" = 1 ] || echo "  - the agentally package (asks for your password)"
if [ -n "$sizes" ]; then
    if [ "$all" = 1 ]; then
        echo "  - your settings, logs and speech models:"
    else
        echo "Kept (delete them too with --all):"
    fi
    echo "$sizes"
fi
[ "$mac" = 1 ] || echo "Other accounts that ran \"agentally setup\" should run \"agentally uninstall\" first; their hooks stay otherwise."
if [ "$yes" = 0 ]; then
    [ -t 0 ] || { echo "not a terminal: run again with --yes to go ahead" >&2; exit 1; }
    printf 'Go ahead? [y/N] '
    read -r answer
    case "$answer" in [yY]*) ;; *) echo "nothing removed"; exit 1 ;; esac
fi

step "agent hooks"
hooks=$("$agentally" hooks status 2>/dev/null || true)
echo "$hooks" | while read -r agent st file; do
    [ -n "$agent" ] || continue
    case "$agent:$st" in
        # pi also to remove its extension from before 0.3.0.
        *:installed|*:outdated|pi:*) "$agentally" hooks uninstall "$agent" ;;
        *:unreadable) echo "$file is unreadable; check it for agentally hooks by hand" ;;
    esac
done
[ -n "$hooks" ] || echo "no agents found"

if [ "$mac" = 0 ] && [ -x /usr/bin/gsettings ]; then
    step "GNOME extension"
    gsettings() { env -u GSETTINGS_BACKEND /usr/bin/gsettings "$@"; }
    for uuid in agentally@agentally vibekey-focus@vibekey; do
        /usr/bin/gnome-extensions disable "$uuid" 2>/dev/null || true
        rm -rf "$data/gnome-shell/extensions/$uuid"
        cur=$(gsettings get org.gnome.shell enabled-extensions 2>/dev/null || true)
        case "$cur" in
            *"'$uuid'"*)
                gsettings set org.gnome.shell enabled-extensions "$(echo "$cur" | sed "s/, '$uuid'//; s/'$uuid', //; s/'$uuid'//")"
                echo "removed $uuid" ;;
        esac
    done
fi

step "services"
if [ "$mac" = 1 ]; then
    domain="gui/$(id -u)"
    for label in "$id" "$id-menubar" "$id-whisper" "$old" "$old-whisper"; do
        launchctl bootout "$domain/$label" 2>/dev/null && echo "stopped $label" || true
        rm -f "$HOME/Library/LaunchAgents/$label.plist"
    done
else
    # Stopping the daemon hands the keys and lights back to the keypad.
    systemctl --user disable --now agentallyd.service agentally-whisper.service 2>/dev/null || true
    rm -rf "$units/agentally-whisper.service.d" "$units/vibekey-whisper.service.d"
    rm -f "$units/default.target.wants/vibekeyd.service" "$units/default.target.wants/vibekey-whisper.service"
    systemctl --user daemon-reload 2>/dev/null || true
    # The tray icons (other desktops) end with the package's autostart entry.
    pkill -u "$(id -u)" -x agentally-tray 2>/dev/null && echo "stopped the tray icons" || true
    echo "stopped and disabled"
fi

if [ "$mac" = 1 ]; then
    step "app"
    for l in "$HOME/.local/bin/agentally" "$HOME/.local/bin/vibekey"; do
        case "$(readlink "$l" 2>/dev/null)" in */Agentally.app/*|*/Vibekey.app/*) rm -f "$l" ;; esac
    done
    # The permissions belong to the app's identity; a later install asks again.
    tccutil reset All "$id" >/dev/null 2>&1 || true
    tccutil reset All "$old" >/dev/null 2>&1 || true
    # The signing keychain and the socket.
    rm -rf "$support" "$HOME/Library/Application Support/vibekey"
    rm -rf "$HOME/Applications/Agentally.app" "$HOME/Applications/Vibekey.app"
    [ ! -d "$app" ] || [ "${app%/Agentally.app}" = "$app" ] || rm -rf "$app"
    echo "removed"
fi

# Links left where the vibekey directories were.
for d in "$config" "$state" "$data" "$HOME/Library/Logs"; do
    [ "$(readlink "$d/vibekey" 2>/dev/null)" != agentally ] || rm -f "$d/vibekey"
done
if [ "$all" = 1 ]; then
    step "settings, logs and speech models"
    for d in $keep; do
        [ ! -e "$d" ] || { rm -rf "$d"; echo "deleted $d"; }
    done
fi

if [ "$mac" = 0 ]; then
    step "package"
    pkgs=$(dpkg-query -W -f '${Package} ${db:Status-Abbrev}\n' agentally vibekey 2>/dev/null | awk '$2 ~ /^[ir]/ {print $1}' | tr '\n' ' ')
    if [ -z "$pkgs" ]; then
        echo "not installed"
    elif [ -t 0 ]; then
        # shellcheck disable=SC2086 # one word per package
        sudo apt-get purge -y -qq -o Dpkg::Use-Pty=0 $pkgs
    elif [ -n "${SUDO_ASKPASS:-}" ]; then
        # No terminal, but a password helper is set up: use it (long form:
        # CI rejects the short option, which other machines lack a helper for).
        # shellcheck disable=SC2086
        sudo --askpass apt-get purge -y -qq -o Dpkg::Use-Pty=0 $pkgs
    else
        echo "remove the package yourself: sudo apt purge $pkgs"
        exit 0
    fi
fi
echo
if [ "$all" = 1 ] || [ -z "$sizes" ]; then
    echo "agentally is removed."
else
    echo "agentally is removed. Your settings and speech models are still there; delete them with:"
    echo "  rm -r$(for d in $keep; do [ -d "$d" ] && printf ' %s' "$d"; done)"
fi
