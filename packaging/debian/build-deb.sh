#!/bin/sh
# Build a Debian/Ubuntu package of vibekey from this checkout:
#   packaging/debian/build-deb.sh        -> target/debian/vibekey_<version>_<arch>.deb
# Needs cargo, dpkg-dev, git, cmake and g++. The package installs the daemon
# and CLI to /usr/bin, the udev rule, the systemd user units, the GNOME Shell
# focus extension and the speech-to-text server. `vibekey setup` does the
# per-user rest, including enabling vibekeyd for that user.
set -eu
cd "$(dirname "$0")/../.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(dpkg --print-architecture)
whisper=$(packaging/build-whisper.sh)
cargo build --release --locked -p vibekeyd -p vibekey

out=target/debian
root=$out/vibekey_${version}_${arch}
rm -rf "$root"
install -d "$root/DEBIAN" "$root/usr/bin" "$root/usr/lib/udev/rules.d" "$root/usr/lib/systemd/user" \
    "$root/usr/lib/vibekey/whisper" "$root/usr/share/vibekey" "$root/usr/share/doc/vibekey" \
    "$root/usr/share/gnome-shell/extensions/vibekey-focus@vibekey"

install -m 0755 -s target/release/vibekeyd target/release/vibekey "$root/usr/bin/"
install -m 0644 packaging/linux/70-vibekey.rules "$root/usr/lib/udev/rules.d/"
install -m 0644 packaging/linux/vibekeyd.service packaging/linux/vibekey-whisper.service "$root/usr/lib/systemd/user/"
install -m 0755 "$whisper/whisper-server" "$root/usr/lib/vibekey/whisper/"
install -m 0644 "$whisper"/*.so* "$root/usr/lib/vibekey/whisper/"
install -m 0644 packaging/gnome-shell/vibekey-focus@vibekey/*.json packaging/gnome-shell/vibekey-focus@vibekey/*.js packaging/gnome-shell/vibekey-focus@vibekey/*.css \
    "$root/usr/share/gnome-shell/extensions/vibekey-focus@vibekey/"
install -m 0755 packaging/setup.sh packaging/check.sh "$root/usr/share/vibekey/"
install -m 0644 README.md docs/CONFIG.md docs/LIGHTS.md docs/VOICE.md docs/PROTOCOL.md "$root/usr/share/doc/vibekey/"
{
    echo "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/"
    echo "Upstream-Name: vibekey"
    echo
    echo "Files: *"
    echo "License: MIT"
    echo
    sed 's/^/ /; s/^ $/ ./' LICENSE
    echo
    echo "Files: crates/vibekey-proto/* crates/vibekey-hid/*"
    echo "Comment: derived from HaloKey (https://github.com/jiangzhuo/halokey)"
    echo "License: MIT"
    echo
    sed 's/^/ /; s/^ $/ ./' THIRD_PARTY_NOTICES.md
    echo
    echo "Files: usr/lib/vibekey/whisper/*"
    echo "Comment: whisper.cpp (https://github.com/ggml-org/whisper.cpp)"
    echo "License: MIT"
    echo
    sed 's/^/ /; s/^ $/ ./' "$whisper/LICENSE.whisper.cpp"
} > "$root/usr/share/doc/vibekey/copyright"
chmod 0644 "$root/usr/share/doc/vibekey/copyright"

# Shared-library dependencies of the programs (libc, libgcc, libstdc++, libgomp).
mkdir -p "$out/shlibs/debian" && printf 'Source: vibekey\n\nPackage: vibekey\nArchitecture: any\n' > "$out/shlibs/debian/control"
deps=$(cd "$out/shlibs" && dpkg-shlibdeps -O -l"$OLDPWD/$root/usr/lib/vibekey/whisper" "$OLDPWD/$root"/usr/bin/* "$OLDPWD/$root"/usr/lib/vibekey/whisper/* 2>/dev/null | sed -n 's/^shlibs:Depends=//p')
size=$(du -sk "$root" | cut -f1)

cat > "$root/DEBIAN/control" <<CONTROL
Package: vibekey
Version: ${version}
Architecture: ${arch}
Maintainer: Jacob Huang <10626516+jacob-huang@users.noreply.github.com>
Installed-Size: ${size}
Depends: ${deps:?dpkg-shlibdeps failed}, curl
Recommends: pipewire-bin, libnotify-bin, zenity
Suggests: gh, wl-clipboard, gnome-shell
Section: utils
Priority: optional
Homepage: https://github.com/jacob-huang/vibekey
Description: open driver for the Ulanzi AU05 Vibe Key keypad
 Runs the Ulanzi AU05 Vibe Key without Ulanzi Studio: a user daemon owns the
 USB receiver, shows AI coding agents' state (Claude Code, Orca) on the
 keypad LEDs, maps taps, double taps, holds and knob turns to shortcuts,
 commands and macros (per application on GNOME), and dictates speech through
 a local whisper.cpp server. Unofficial; not affiliated with Ulanzi.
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
    # Before 0.2.7 the package enabled vibekeyd for every account, so it also
    # ran for service accounts. Now `vibekey setup` enables it per user. Keep
    # it for accounts that ran the setup (its speech-to-text drop-in or Claude
    # Code hooks), stop it for the others.
    migrate=0
    if [ -n "$2" ] && dpkg --compare-versions "$2" lt 0.2.7 \
        && [ "$(systemctl --global is-enabled vibekeyd.service 2>/dev/null)" = enabled ]; then
        migrate=1
        getent passwd | awk -F: '$3 >= 1000 && $3 < 60000 {print $1 ":" $6}' | while IFS=: read -r user home; do
            [ -d "$home" ] || continue
            if [ -d "$home/.config/systemd/user/vibekey-whisper.service.d" ] \
                || grep -qs "vibekey" "$home/.claude/settings.json"; then
                runuser -u "$user" -- sh -c 'd="$1/.config/systemd/user/default.target.wants" && mkdir -p "$d" && ln -sf /usr/lib/systemd/user/vibekeyd.service "$d/vibekeyd.service"' sh "$home" || true
            fi
        done
        systemctl --global disable vibekeyd.service >/dev/null 2>&1 || true
    fi
    # On an update restart what runs; a new install starts with `vibekey setup`.
    if [ -n "$2" ]; then
        for user in $(loginctl list-users --no-legend 2>/dev/null | awk '$1 >= 1000 {print $2}'); do
            as() { timeout 20 systemctl --user --machine="$user@.host" "$@" >/dev/null 2>&1; }
            as daemon-reload || true
            if [ "$migrate" = 1 ] && ! as is-enabled vibekeyd.service; then
                as stop vibekeyd.service || true
            else
                as try-restart vibekeyd.service || true
            fi
            as try-restart vibekey-whisper.service || true
        done
    fi
    # Quoted, not a here-document: nothing here may be expanded or run (this
    # runs as root).
    # The one-line installer sets VIBEKEY_INSTALLER and runs the setup itself.
    [ -n "$2" ] || [ -n "$VIBEKEY_INSTALLER" ] || echo 'vibekey: run "vibekey setup" as your own user to start the daemon and set up voice input and Claude Code hooks.'
fi
SCRIPT
cat > "$root/DEBIAN/prerm" <<'SCRIPT'
#!/bin/sh
set -e
if [ "$1" = remove ] || [ "$1" = purge ]; then
    systemctl --global disable vibekeyd.service >/dev/null 2>&1 || true
    for user in $(loginctl list-users --no-legend 2>/dev/null | awk '$1 >= 1000 {print $2}'); do
        timeout 20 systemctl --user --machine="$user@.host" stop vibekeyd.service vibekey-whisper.service >/dev/null 2>&1 || true
    done
    echo 'vibekey: Claude Code hooks stay in ~/.claude/settings.json; remove them with "vibekey hooks uninstall" before removing the package.'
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
echo "$PWD/$out/vibekey_${version}_${arch}.deb"
