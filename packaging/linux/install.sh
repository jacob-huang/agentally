#!/bin/sh
# Build and install vibekeyd + vibekey for the current user, then (re)start the
# systemd user service. The udev rule needs root and is installed separately:
#   sudo install -m 0644 packaging/linux/70-vibekey.rules /etc/udev/rules.d/
#   sudo udevadm control --reload-rules && sudo udevadm trigger --subsystem-match=hidraw --subsystem-match=input --action=change
#   (or replug the receiver; --attr-match=idVendor would miss the input nodes)
set -eu
cd "$(dirname "$0")/../.."
cargo build --release -p vibekeyd -p vibekey
install -d "$HOME/.local/bin" "$HOME/.config/systemd/user"
# Stop first so the running binary can be replaced and the keys handed back.
systemctl --user stop vibekeyd.service 2>/dev/null || true
install -m 0755 target/release/vibekeyd target/release/vibekey "$HOME/.local/bin/"
install -m 0644 packaging/linux/vibekeyd.service "$HOME/.config/systemd/user/"
systemctl --user daemon-reload
systemctl --user enable --now vibekeyd.service
[ -f /etc/udev/rules.d/70-vibekey.rules ] || echo "warning: udev rule not installed; see the comment at the top of this script"
cmp -s packaging/linux/70-vibekey.rules /etc/udev/rules.d/70-vibekey.rules 2>/dev/null \
  || echo "warning: the installed udev rule differs from packaging/linux/70-vibekey.rules; reinstall it (see the top of this script)"
systemctl --user --no-pager status vibekeyd.service | head -5
echo "installed; run packaging/linux/check.sh to verify"
