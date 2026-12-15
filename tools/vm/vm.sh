#!/bin/bash
# Test machines for agentally's tray icons on desktops other than GNOME,
# and for the GNOME extension on a real GNOME session (see README.md here).
# QEMU + KVM, no libvirt. Each machine is a disk layered on the Ubuntu cloud
# image, set up by cloud-init with a desktop, auto-login, SSH and the guest
# agent. One machine at a time.
#
#   vm.sh create NAME DESKTOP   DESKTOP: gnome | kde | cinnamon | xfce | sway | hyprland
#   vm.sh start NAME            boots headless; SSH on localhost:2222
#   vm.sh ssh NAME [CMD...]     runs as the test user
#   vm.sh shot NAME FILE.png    screenshot of the virtual screen
#   vm.sh stop NAME             powers it off and waits until it is off
#   vm.sh running NAME          exit status 0 when it runs
#   vm.sh qmp NAME JSON         one QEMU monitor command
#   vm.sh delete NAME
set -euo pipefail
# The machines' disks (gigabytes each) and the base image.
V=${AGENTALLY_VM_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/agentally-vm}
mkdir -p "$V"
BASE=$V/base/resolute-server-cloudimg-amd64.img
PORT=2222
KEY=$HOME/.ssh/id_ed25519
die() { echo "vm.sh: $*" >&2; exit 1; }

packages() {
    case $1 in
        gnome) echo "ubuntu-desktop-minimal" ;;
        kde) echo "kde-plasma-desktop sddm" ;;
        cinnamon) echo "cinnamon-desktop-environment lightdm slick-greeter" ;;
        xfce) echo "xubuntu-core lightdm" ;;
        # swaybar (Sway's own) has a tray; Hyprland gets Waybar.
        sway) echo "sway foot" ;;
        hyprland) echo "hyprland waybar foot fonts-font-awesome" ;;
        *) die "unknown desktop $1 (gnome, kde, cinnamon, xfce, sway, hyprland)" ;;
    esac
}

autologin() {
    # cloud-init write_files entry for the display manager's auto-login.
    local path body
    case $1 in
        gnome) path=/etc/gdm3/custom.conf
             body=$'[daemon]\nAutomaticLoginEnable=true\nAutomaticLogin=tester' ;;
        kde) path=/etc/sddm.conf.d/autologin.conf
             body=$'[Autologin]\nUser=tester\nSession=plasma' ;;
        cinnamon) path=/etc/lightdm/lightdm.conf.d/50-autologin.conf
             body=$'[Seat:*]\nautologin-user=tester\nautologin-session=cinnamon' ;;
        xfce) path=/etc/lightdm/lightdm.conf.d/50-autologin.conf
             body=$'[Seat:*]\nautologin-user=tester\nautologin-session=xubuntu' ;;
        sway|hyprland)
            # No display manager: log in on the first console and start the
            # compositor from the login shell, with software rendering for
            # Sway (the virtual GPU has no 3D).
            entry /etc/systemd/system/getty@tty1.service.d/autologin.conf \
                $'[Service]\nExecStart=\nExecStart=-/sbin/agetty --autologin tester --noclear %I $TERM'
            local start
            if [ "$1" = sway ]; then
                start='WLR_RENDERER=pixman WLR_NO_HARDWARE_CURSORS=1 exec sway'
            else
                start='exec Hyprland -c /etc/vm-hyprland.conf > /tmp/hyprland.log 2>&1'
            fi
            entry /etc/profile.d/zz-vm-desktop.sh \
                "if [ \"\$(id -un)\" = tester ] && [ \"\$(tty)\" = /dev/tty1 ] && [ -z \"\$WAYLAND_DISPLAY\" ]; then $start; fi"
            [ "$1" = hyprland ] && entry /etc/vm-hyprland.conf \
                $'monitor = , preferred, auto, 1\nexec-once = waybar\nmisc {\n    disable_hyprland_logo = true\n    disable_splash_rendering = true\n}\necosystem {\n    no_update_news = true\n    no_donation_nag = true\n}'
            return ;;
    esac
    entry "$path" "$body"
}

entry() {
    # One cloud-init write_files entry.
    printf '  - path: %s\n    content: |\n' "$1"
    printf '      %s\n' "${2//$'\n'/$'\n'      }"
}

nolock() {
    # A script, run as the test user at login, that stops screen locking
    # and blanking: nobody watches these screens.
    case $1 in
        gnome) cat <<'EOS'
gsettings set org.gnome.desktop.screensaver lock-enabled false
gsettings set org.gnome.desktop.session idle-delay 0
gsettings set org.gnome.settings-daemon.plugins.power sleep-inactive-ac-type nothing
EOS
        ;;
        kde) cat <<'EOS'
kwriteconfig6 --file kscreenlockerrc --group Daemon --key Autolock false
kwriteconfig6 --file kscreenlockerrc --group Daemon --key LockOnResume false
kwriteconfig6 --file powerdevilrc --group AC --group Display --key TurnOffDisplayWhenIdle false
kwriteconfig6 --file powerdevilrc --group AC --group Display --key DimDisplayWhenIdle false
EOS
        ;;
        cinnamon) cat <<'EOS'
gsettings set org.cinnamon.desktop.screensaver lock-enabled false
gsettings set org.cinnamon.desktop.session idle-delay 0
gsettings set org.cinnamon.settings-daemon.plugins.power sleep-display-ac 0
EOS
        ;;
        xfce) cat <<'EOS'
xset s off -dpms
xfconf-query -c xfce4-screensaver -p /saver/enabled -n -t bool -s false
xfconf-query -c xfce4-power-manager -p /xfce4-power-manager/dpms-enabled -n -t bool -s false
EOS
        ;;
        # Sway and Hyprland neither lock nor blank unless told to.
        *) echo true ;;
    esac
}

base() {
    # Ubuntu's cloud image, checked against the checksums Ubuntu signs.
    [ -f "$BASE" ] && return
    local url=https://cloud-images.ubuntu.com/resolute/current dir=${BASE%/*} f=${BASE##*/}
    local keyring=/usr/share/keyrings/ubuntu-cloudimage-keyring.gpg
    [ -f "$keyring" ] || die "no $keyring (package ubuntu-cloudimage-keyring)"
    mkdir -p "$dir"
    curl -fsSL -o "$dir/SHA256SUMS" "$url/SHA256SUMS"
    curl -fsSL -o "$dir/SHA256SUMS.gpg" "$url/SHA256SUMS.gpg"
    gpgv --keyring "$keyring" "$dir/SHA256SUMS.gpg" "$dir/SHA256SUMS" || die "SHA256SUMS: bad signature"
    curl -fL --progress-bar -o "$BASE.part" "$url/$f"
    (cd "$dir" && grep " \*\?$f\$" SHA256SUMS | sed "s/$f\$/$f.part/" | sha256sum -c --quiet) \
        || { rm -f "$BASE.part"; die "$f: checksum mismatch"; }
    mv "$BASE.part" "$BASE"
}

create() {
    local name=$1 desktop=$2 d=$V/$1
    [ -e "$d" ] && die "$name exists"
    base
    mkdir -p "$d"
    echo "$desktop" > "$d/desktop"
    # Relative, so the directory can move.
    qemu-img create -q -f qcow2 -b "../base/${BASE##*/}" -F qcow2 "$d/disk.qcow2" 25G
    cat > "$d/user-data" <<EOF
#cloud-config
hostname: $name
users:
  - name: tester
    groups: [sudo]
    shell: /bin/bash
    lock_passwd: true
    sudo: "ALL=(ALL) NOPASSWD:ALL"
    ssh_authorized_keys:
      - $(cat "$KEY.pub")
package_update: true
packages: [qemu-guest-agent]
write_files:
$(autologin "$desktop")
  - path: /usr/local/bin/vm-nolock
    permissions: "0755"
    content: |
      #!/bin/sh
$(nolock "$desktop" | sed 's/^/      /')
  - path: /etc/xdg/autostart/vm-nolock.desktop
    content: |
      [Desktop Entry]
      Type=Application
      Name=No screen locking (test machine)
      Exec=/usr/local/bin/vm-nolock
runcmd:
  # Keep the auto-login file written above when the package brings its own.
  - DEBIAN_FRONTEND=noninteractive apt-get install -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold $(packages "$desktop")
  - systemctl set-default graphical.target
  # GNOME's first-login wizard would sit over the desktop.
  - apt-get purge -y gnome-initial-setup 2>/dev/null || true
  - [sh, -c, "if [ -x /usr/sbin/lightdm ]; then echo /usr/sbin/lightdm > /etc/X11/default-display-manager; systemctl disable gdm3 2>/dev/null; systemctl enable --force lightdm; fi"]
  - systemctl enable --now qemu-guest-agent
power_state:
  mode: reboot
  message: desktop installed
EOF
    printf 'instance-id: %s\nlocal-hostname: %s\n' "$name" "$name" > "$d/meta-data"
    cloud-localds "$d/seed.img" "$d/user-data" "$d/meta-data"
    echo "created $name ($desktop); start it with: vm.sh start $name"
}

running() {
    [ -f "$V/$1/qemu.pid" ] && kill -0 "$(cat "$V/$1/qemu.pid")" 2>/dev/null
}

start() {
    local d=$V/$1
    [ -d "$d" ] || die "no machine $1"
    running "$1" && die "$1 is running"
    rm -f "$d/qmp.sock" "$d/qga.sock"
    qemu-system-x86_64 -name "$1" -enable-kvm -cpu host -smp 4 -m 6144 \
        -drive file="$d/disk.qcow2",if=virtio \
        -drive file="$d/seed.img",if=virtio,format=raw,readonly=on \
        -netdev user,id=n0,hostfwd=tcp:127.0.0.1:$PORT-:22 -device virtio-net-pci,netdev=n0 \
        -device virtio-vga -display none \
        -device qemu-xhci -device usb-tablet \
        -chardev socket,id=qga0,path="$d/qga.sock",server=on,wait=off \
        -device virtio-serial -device virtserialport,chardev=qga0,name=org.qemu.guest_agent.0 \
        -qmp unix:"$d/qmp.sock",server=on,wait=off \
        -serial file:"$d/serial.log" \
        -daemonize -pidfile "$d/qemu.pid"
    echo "started $1 (pid $(cat "$d/qemu.pid")); SSH: vm.sh ssh $1"
}

sshto() {
    local name=$1; shift
    ssh -q -i "$KEY" -p $PORT -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
        -o ConnectTimeout=5 tester@127.0.0.1 "$@"
}

qmp() {
    python3 - "$V/$1/qmp.sock" "$2" <<'PY'
import json, socket, sys
s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); f = s.makefile("rw")
f.readline()
for cmd in ('{"execute":"qmp_capabilities"}', sys.argv[2]):
    f.write(cmd + "\n"); f.flush()
    while True:
        r = json.loads(f.readline())
        if "event" not in r:
            break
print(json.dumps(r))
PY
}

stop() {
    running "$1" || { echo "$1 is off"; return; }
    # Over SSH when it answers: Plasma meets the power button with a dialog
    # that waits for a click. Otherwise the button, which a machine still
    # booting ignores, so ask again every 10 s.
    local i
    for i in $(seq 0 89); do
        if [ $((i % 10)) = 0 ]; then
            if sshto "$1" true 2>/dev/null; then
                sshto "$1" 'sudo systemctl poweroff' || true
            else
                qmp "$1" '{"execute":"system_powerdown"}' >/dev/null
            fi
        fi
        running "$1" || { echo "$1 is off"; return; }
        sleep 1
    done
    die "$1 still runs after 90 s; to pull the plug: vm.sh qmp $1 '{\"execute\":\"quit\"}'"
}

shot() {
    local ppm=$V/$1/shot.ppm
    qmp "$1" "{\"execute\":\"screendump\",\"arguments\":{\"filename\":\"$ppm\"}}" >/dev/null
    python3 -c "import sys; from PIL import Image; Image.open(sys.argv[1]).save(sys.argv[2])" "$ppm" "$2"
    rm -f "$ppm"
}

case ${1:-} in
    create) create "$2" "$3" ;;
    start) start "$2" ;;
    ssh) sshto "${@:2}" ;;
    shot) shot "$2" "$3" ;;
    qmp) qmp "$2" "$3" ;;
    stop) stop "$2" ;;
    running) if running "$2"; then echo "$2 is running"; else echo "$2 is off"; exit 1; fi ;;
    delete) ! running "$2" || kill "$(cat "$V/$2/qemu.pid")"; rm -rf "${V:?}/$2"; echo "deleted $2" ;;
    *) sed -n '2,14p' "$0"; exit 2 ;;
esac
