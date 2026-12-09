#!/bin/sh
# Install the vibekey focus GNOME Shell extension for the current user.
# It reports the focused application to vibekeyd for [profiles] bindings.
set -eu
uuid=vibekey-focus@vibekey
src=$(dirname "$0")/$uuid
dst=${XDG_DATA_HOME:-$HOME/.local/share}/gnome-shell/extensions/$uuid
mkdir -p "$dst"
cp "$src/metadata.json" "$src/extension.js" "$dst/"
echo "installed to $dst"
if gnome-extensions enable "$uuid" 2>/dev/null; then
    echo "enabled; check with: vibekey status   (line \"bindings\")"
else
    # GNOME Shell on Wayland only discovers new extensions at login. Mark it
    # enabled now so it starts at the next login.
    cur=$(gsettings get org.gnome.shell enabled-extensions)
    case "$cur" in
        *"'$uuid'"*) ;;
        "@as []") gsettings set org.gnome.shell enabled-extensions "['$uuid']" ;;
        *) gsettings set org.gnome.shell enabled-extensions "$(echo "$cur" | sed "s/]\$/, '$uuid']/")" ;;
    esac
    echo "GNOME Shell picks up new extensions at login: log out and back in,"
    echo "then check with: gnome-extensions info $uuid; vibekey status"
fi
