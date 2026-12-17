#!/bin/sh
# Build a Debian/Ubuntu package of agentally from this checkout:
#   packaging/debian/build-deb.sh        -> target/debian/agentally_<version>_<arch>.deb
# Needs cargo, dpkg-dev, git, cmake and g++. The package installs the daemon
# and CLI to /usr/bin, the udev rule, the systemd user units, the GNOME Shell
# focus extension and the speech-to-text server. `agentally setup` does the
# per-user rest, including enabling agentallyd for that user.
set -eu
cd "$(dirname "$0")/../.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(dpkg --print-architecture)
whisper=$(packaging/build-whisper.sh)
cargo build --release --locked -p agentallyd -p agentally
# Separately: --bin would apply to every package named with it.
cargo build --release --locked -p agentally-menubar --bin agentally-tray

out=target/debian
root=$out/agentally_${version}_${arch}
rm -rf "$root"
install -d "$root/DEBIAN" "$root/usr/bin" "$root/usr/lib/udev/rules.d" "$root/usr/lib/systemd/user" \
    "$root/usr/lib/agentally/whisper" "$root/usr/share/agentally" "$root/usr/share/doc/agentally" \
    "$root/usr/share/gnome-shell/extensions/agentally@agentally" "$root/etc/xdg/autostart" \
    "$root/usr/share/applications"

install -m 0755 -s target/release/agentallyd target/release/agentally target/release/agentally-tray "$root/usr/bin/"
# The command's name before 0.3.0: hooks and scripts written then call it.
ln -s agentally "$root/usr/bin/vibekey"
install -m 0644 packaging/linux/70-agentally.rules "$root/usr/lib/udev/rules.d/"
# Tray icons on desktops other than GNOME, started at login.
install -m 0644 packaging/linux/agentally-tray.desktop "$root/etc/xdg/autostart/"
echo /etc/xdg/autostart/agentally-tray.desktop > "$root/DEBIAN/conffiles"
# "Agentally" in the app list: `agentally start`, after a quit. Not named
# agentally.desktop: GNOME Shell would then file agentally's notifications
# (notify-send -a agentally) under this app and drop each one as soon as
# notify-send exits.
install -m 0644 packaging/linux/io.github.jacob_huang.agentally.desktop "$root/usr/share/applications/"
install -m 0644 packaging/linux/agentallyd.service packaging/linux/agentally-whisper.service "$root/usr/lib/systemd/user/"
install -m 0755 "$whisper/whisper-server" "$root/usr/lib/agentally/whisper/"
install -m 0644 "$whisper"/*.so* "$root/usr/lib/agentally/whisper/"
install -m 0644 packaging/gnome-shell/agentally@agentally/*.json packaging/gnome-shell/agentally@agentally/*.js packaging/gnome-shell/agentally@agentally/*.css \
    "$root/usr/share/gnome-shell/extensions/agentally@agentally/"
# The menu shows its own version next to agentallyd's (`version-name`).
sed -i "s/^  \"uuid\": \"agentally@agentally\",\$/&\n  \"version-name\": \"$version\",/" \
    "$root/usr/share/gnome-shell/extensions/agentally@agentally/metadata.json"
install -m 0755 packaging/setup.sh packaging/check.sh packaging/uninstall.sh "$root/usr/share/agentally/"
install -m 0644 README.md docs/CONFIG.md docs/LIGHTS.md docs/VOICE.md docs/PROTOCOL.md "$root/usr/share/doc/agentally/"
# Licences of the Rust crates compiled in.
python3 packaging/rust-licenses.py "$root/usr/share/doc/agentally/RUST-DEPENDENCIES" \
    "$(rustc -vV | sed -n 's/^host: //p')" agentallyd agentally agentally-menubar
chmod 0644 "$root/usr/share/doc/agentally/RUST-DEPENDENCIES"
{
    echo "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/"
    echo "Upstream-Name: agentally"
    echo
    echo "Files: *"
    echo "License: MIT"
    echo
    sed 's/^/ /; s/^ $/ ./' LICENSE
    echo
    echo "Files: crates/agentally-proto/* crates/agentally-hid/*"
    echo "Comment: derived from HaloKey (https://github.com/jiangzhuo/halokey)"
    echo "License: MIT"
    echo
    sed 's/^/ /; s/^ $/ ./' THIRD_PARTY_NOTICES.md
    echo
    echo "Files: usr/bin/*"
    echo "Comment: the programs also contain Rust crates under their own licences"
    echo " (MIT, Apache-2.0, BSD and others); /usr/share/doc/agentally/RUST-DEPENDENCIES"
    echo " has each crate and its licence text."
    echo "License: MIT"
    echo
    echo "Files: usr/lib/agentally/whisper/*"
    echo "Comment: whisper.cpp (https://github.com/ggml-org/whisper.cpp)"
    echo "License: MIT"
    echo
    sed 's/^/ /; s/^ $/ ./' "$whisper/LICENSE.whisper.cpp"
} > "$root/usr/share/doc/agentally/copyright"
chmod 0644 "$root/usr/share/doc/agentally/copyright"

# Shared-library dependencies of the programs (libc, libgcc, libstdc++, libgomp).
mkdir -p "$out/shlibs/debian" && printf 'Source: agentally\n\nPackage: agentally\nArchitecture: any\n' > "$out/shlibs/debian/control"
deps=$(cd "$out/shlibs" && dpkg-shlibdeps -O -l"$OLDPWD/$root/usr/lib/agentally/whisper" "$OLDPWD/$root"/usr/bin/* "$OLDPWD/$root"/usr/lib/agentally/whisper/* 2>/dev/null | sed -n 's/^shlibs:Depends=//p')
size=$(du -sk "$root" | cut -f1)

cat > "$root/DEBIAN/control" <<CONTROL
Package: agentally
Version: ${version}
Architecture: ${arch}
Maintainer: Jacob Huang <10626516+jacob-huang@users.noreply.github.com>
Installed-Size: ${size}
Depends: ${deps:?dpkg-shlibdeps failed}, curl
Recommends: pipewire-bin, libnotify-bin, zenity
Suggests: gh, wl-clipboard, gnome-shell
Conflicts: vibekey
Replaces: vibekey
Section: utils
Priority: optional
Homepage: https://github.com/jacob-huang/agentally
Description: your AI coding agents on a keypad
 Agentally shows the state of AI coding agents (Claude Code, Codex, pi,
 Orca) on the LEDs of a Ulanzi Vibekey AU05 keypad, in the GNOME top bar and in
 the tray of other desktops (KDE Plasma, Cinnamon, XFCE), lets
 the knob pick the agent that needs you, and dictates to it through a
 local whisper.cpp server. A user daemon owns the USB receiver; taps,
 double taps, holds and knob turns run shortcuts, commands and macros,
 per application on GNOME. Unofficial: not affiliated with or endorsed by
 Ulanzi; Vibe Key is Ulanzi's trademark.
CONTROL

cat > "$root/DEBIAN/postinst" <<'SCRIPT'
#!/bin/sh
set -e
if [ "$1" = configure ]; then
    if command -v udevadm >/dev/null; then
        udevadm control --reload-rules || true
        udevadm trigger --subsystem-match=hidraw --subsystem-match=input --action=change || true
        udevadm trigger --subsystem-match=misc --sysname-match=uinput --action=change || true
    fi
    # Before 0.3.0 the package was called vibekey (dpkg removed it just now,
    # stopping its services). Carry each user's enabled services and
    # speech-to-text settings over to the new names; the daemon moves the
    # directories, `agentally setup` the hooks and the GNOME extension.
    migrated=$(getent passwd | awk -F: '$3 >= 1000 && $3 < 60000 {print $1 ":" $6}' | while IFS=: read -r user home; do
        u="$home/.config/systemd/user"
        [ -L "$u/default.target.wants/vibekeyd.service" ] || [ -d "$u/vibekey-whisper.service.d" ] || continue
        runuser -u "$user" -- sh -c '
            u=$1 w=$1/default.target.wants
            for pair in vibekeyd/agentallyd vibekey-whisper/agentally-whisper; do
                old=${pair%/*}.service new=${pair#*/}.service
                [ ! -L "$w/$old" ] || { ln -sf "/usr/lib/systemd/user/$new" "$w/$new"; rm -f "$w/$old"; }
            done
            if [ -f "$u/vibekey-whisper.service.d/vibekey.conf" ] && [ ! -e "$u/agentally-whisper.service.d" ]; then
                mkdir -p "$u/agentally-whisper.service.d"
                mv "$u/vibekey-whisper.service.d/vibekey.conf" "$u/agentally-whisper.service.d/agentally.conf"
                rmdir "$u/vibekey-whisper.service.d" 2>/dev/null || true
            fi' sh "$u" || true
        echo "$user"
    done)
    # Restart what runs (an update), or start what was just carried over.
    for user in $(loginctl list-users --no-legend 2>/dev/null | awk '$1 >= 1000 {print $2}'); do
        as() { timeout 20 systemctl --user --machine="$user@.host" "$@" >/dev/null 2>&1; }
        as daemon-reload || true
        # Since 0.3.17 speech-to-text is wanted by agentallyd.service, not at
        # login on its own: move an enabled one over.
        if as is-enabled agentally-whisper.service; then
            as reenable agentally-whisper.service || true
        fi
        for unit in agentallyd.service agentally-whisper.service; do
            if [ -n "$2" ]; then
                as try-restart "$unit" || true
            elif as is-enabled "$unit"; then
                as restart "$unit" || true
            fi
        done
    done
    # Quoted, not a here-document: nothing here may be expanded or run (this
    # runs as root).
    # The one-line installer sets AGENTALLY_INSTALLER (before 0.3.0
    # VIBEKEY_INSTALLER) and runs the setup itself.
    if [ -n "$migrated" ]; then
        echo 'agentally: vibekey is now called agentally. Run "agentally setup" once as your own user to move the agent hooks and the GNOME extension to the new name.'
    elif [ -z "$2" ] && [ -z "${AGENTALLY_INSTALLER:-}${VIBEKEY_INSTALLER:-}" ]; then
        echo 'agentally: run "agentally setup" as your own user to start the daemon and set up voice input and agent hooks.'
    fi
fi
SCRIPT
cat > "$root/DEBIAN/prerm" <<'SCRIPT'
#!/bin/sh
set -e
if [ "$1" = remove ] || [ "$1" = purge ]; then
    systemctl --global disable agentallyd.service >/dev/null 2>&1 || true
    for user in $(loginctl list-users --no-legend 2>/dev/null | awk '$1 >= 1000 {print $2}'); do
        timeout 20 systemctl --user --machine="$user@.host" stop agentallyd.service agentally-whisper.service >/dev/null 2>&1 || true
    done
    echo 'agentally: accounts that ran "agentally setup" but not "agentally uninstall" keep their agent hooks; remove those by hand from the agent settings.'
fi
SCRIPT
cat > "$root/DEBIAN/postrm" <<'SCRIPT'
#!/bin/sh
set -e
if [ "$1" = remove ] || [ "$1" = purge ]; then
    command -v udevadm >/dev/null && udevadm control --reload-rules || true
fi
SCRIPT
chmod 0755 "$root/DEBIAN/postinst" "$root/DEBIAN/prerm" "$root/DEBIAN/postrm"

dpkg-deb --root-owner-group --build "$root" "$out/" >/dev/null
echo "$PWD/$out/agentally_${version}_${arch}.deb"
