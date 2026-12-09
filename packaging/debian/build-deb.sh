#!/bin/sh
# Build a Debian/Ubuntu package of vibekey from this checkout:
#   packaging/debian/build-deb.sh        -> target/debian/vibekey_<version>_<arch>.deb
# Needs cargo and dpkg-deb. The package installs the daemon and CLI to
# /usr/bin, the udev rule, the systemd user unit (enabled for every user),
# the GNOME Shell focus extension, and the whisper.cpp setup script under
# /usr/share/vibekey (speech-to-text stays a per-user, opt-in step).
set -eu
cd "$(dirname "$0")/../.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
rev=${DEB_REVISION:-1}
arch=$(dpkg --print-architecture)
cargo build --release --locked -p vibekeyd -p vibekey

out=target/debian
root=$out/vibekey_${version}-${rev}_${arch}
rm -rf "$root"
install -d "$root/DEBIAN" "$root/usr/bin" "$root/usr/lib/udev/rules.d" "$root/usr/lib/systemd/user" \
    "$root/usr/share/vibekey" "$root/usr/share/doc/vibekey" \
    "$root/usr/share/gnome-shell/extensions/vibekey-focus@vibekey"

install -m 0755 -s target/release/vibekeyd target/release/vibekey "$root/usr/bin/"
install -m 0644 packaging/linux/70-vibekey.rules "$root/usr/lib/udev/rules.d/"
sed 's#^ExecStart=.*#ExecStart=/usr/bin/vibekeyd#' packaging/linux/vibekeyd.service > "$root/usr/lib/systemd/user/vibekeyd.service"
chmod 0644 "$root/usr/lib/systemd/user/vibekeyd.service"
install -m 0644 packaging/gnome-shell/vibekey-focus@vibekey/metadata.json packaging/gnome-shell/vibekey-focus@vibekey/extension.js \
    "$root/usr/share/gnome-shell/extensions/vibekey-focus@vibekey/"
install -m 0755 packaging/linux/whisper-setup.sh packaging/linux/check.sh "$root/usr/share/vibekey/"
install -m 0644 packaging/linux/vibekey-whisper.service "$root/usr/share/vibekey/"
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
} > "$root/usr/share/doc/vibekey/copyright"
chmod 0644 "$root/usr/share/doc/vibekey/copyright"

# Shared-library dependencies of the two binaries (libc, libgcc).
mkdir -p "$out/shlibs/debian" && printf 'Source: vibekey\n\nPackage: vibekey\nArchitecture: any\n' > "$out/shlibs/debian/control"
deps=$(cd "$out/shlibs" && dpkg-shlibdeps -O "$OLDPWD/$root/usr/bin/vibekeyd" "$OLDPWD/$root/usr/bin/vibekey" 2>/dev/null | sed -n 's/^shlibs:Depends=//p')
size=$(du -sk "$root" | cut -f1)

cat > "$root/DEBIAN/control" <<CONTROL
Package: vibekey
Version: ${version}-${rev}
Architecture: ${arch}
Maintainer: Jacob Huang <10626516+jacob-huang@users.noreply.github.com>
Installed-Size: ${size}
Depends: ${deps:-libc6}
Recommends: curl
Suggests: git, cmake, g++, wl-clipboard, gnome-shell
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
    systemctl --global enable vibekeyd.service >/dev/null 2>&1 || true
    # Quoted delimiter: nothing in the message may be expanded or run (this
    # runs as root).
    cat <<'MSG'
vibekey: the daemon starts at your next login, or now with:
    systemctl --user daemon-reload && systemctl --user start vibekeyd
Optional, as your user: /usr/share/vibekey/whisper-setup.sh (voice input),
vibekey hooks install (Claude Code -> LEDs), then /usr/share/vibekey/check.sh.
MSG
fi
SCRIPT
cat > "$root/DEBIAN/prerm" <<'SCRIPT'
#!/bin/sh
set -e
if [ "$1" = remove ] || [ "$1" = purge ]; then
    systemctl --global disable vibekeyd.service >/dev/null 2>&1 || true
    echo "vibekey: stop running daemons with: systemctl --user stop vibekeyd"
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
echo "$out/vibekey_${version}-${rev}_${arch}.deb"
