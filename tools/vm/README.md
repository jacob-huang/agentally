# Test machines for the tray icons

`agentally-tray` shows agents in the tray of Linux desktops other than GNOME.
These scripts test it on KDE Plasma, Cinnamon, XFCE, Sway (with swaybar)
and Hyprland (with Waybar) in QEMU virtual
machines, with no keypad and no real agents.

Needs QEMU with KVM (`qemu-system-x86`, `qemu-utils`, `cloud-image-utils` on
Ubuntu, and membership of the `kvm` group), Python 3 with Pillow for
screenshots, and an SSH key in `~/.ssh/id_ed25519`. Each machine takes 6 GB
of memory while it runs and 5 to 8 GB of disk; they live in
`~/.cache/agentally-vm` (or `$AGENTALLY_VM_DIR`). The machines share SSH
port 2222, so run one at a time.

| Script | What it does |
| --- | --- |
| `vm.sh` | Creates, starts, stops and deletes the machines: Ubuntu's cloud image (checked against its signed checksums) plus a desktop, logged in automatically, with screen locking and blanking off. `vm.sh ssh`, `vm.sh shot` (screenshot) and `vm.sh qmp` (QEMU monitor) work on a running one. |
| `click.sh` | Clicks at a screen position (1280 × 800) through QEMU's virtual tablet. |
| `fakedaemon.py` | Stands in for agentallyd's socket: always connected, sessions from a JSON file, every request logged. |
| `sessions.py` | Writes that JSON file: `1:claude:waiting:orca` is agent 1, Claude Code, waiting, in Orca; `2:codex:working:pids=4242,4200:cwd=/tmp/web-shop` gives agent 2 processes and a folder, for bring-to-front. |

## A test run

```sh
tools/vm/vm.sh create kde kde     # once; the first boot installs the desktop (7 minutes)
tools/vm/vm.sh start kde
packaging/debian/build-deb.sh
scp -P 2222 target/debian/agentally_*.deb tools/vm/fakedaemon.py tools/vm/sessions.py tester@127.0.0.1:/tmp/
tools/vm/vm.sh ssh kde 'sudo apt-get install -y /tmp/agentally_*.deb && agentally setup --no-voice --no-hooks'
```

Then, in the machine, show eight agents from the stand-in (the tray started
at login talks to the real daemon; stop it first, in a separate command so
`pkill` does not match its own command line):

```sh
tools/vm/vm.sh ssh kde 'pkill -x agentally-tray'
tools/vm/vm.sh ssh kde 'export DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus AGENTALLY_SOCKET=/tmp/fake.sock
  python3 /tmp/sessions.py /tmp/s.json 1:claude:waiting:orca 2:codex:working 3:claude:done 4:pi:working \
      5:gemini:idle 6:claude:error 7:codex:working 8:claude:done
  (setsid python3 /tmp/fakedaemon.py /tmp/fake.sock /tmp/s.json /tmp/fake.log >/dev/null 2>&1 &)
  sleep 1; (setsid agentally-tray >/tmp/tray.log 2>&1 &)'
tools/vm/vm.sh shot kde /tmp/tray.png
```

Rewrite the sessions file to change the agents; the tray follows within a
second. A click on an agent in Orca shows up in `/tmp/fake.log` as
`orca.show`. On Cinnamon and XFCE (X11) add `DISPLAY=:0`, and on XFCE
`XDG_CURRENT_DESKTOP=XFCE` so the tray keeps its icons in order there.
Sway and Hyprland log in on the first console (no display manager) and
render in software; from SSH the tray needs their session's variables:

```sh
# Sway
export SWAYSOCK=$(ls /run/user/1000/sway-ipc.*.sock) WAYLAND_DISPLAY=wayland-1 XDG_RUNTIME_DIR=/run/user/1000
# Hyprland
export HYPRLAND_INSTANCE_SIGNATURE=$(ls /run/user/1000/hypr/) WAYLAND_DISPLAY=wayland-1 XDG_RUNTIME_DIR=/run/user/1000
```

Tiling compositors do not overlap windows: put the two terminals on
different workspaces (`swaymsg "workspace 2; exec foot ..."`,
`hyprctl dispatch exec "[workspace 2 silent] foot ..."`) and check that a
click switches to the agent's workspace.

## What to look for

- Six marks in ID order, then "+2"; one grey circle with no agents.
- The ID cut out of each mark, readable on light and dark panels.
- Right click (or, on Xubuntu, left click): the menu lists every agent.
- Left click on an agent in Orca, or its line in the menu: `orca.show`.
- Bring-to-front outside Orca: open two terminal windows in different
  folders, each starting with `bash -c 'echo $$ > /tmp/a.pid; exec bash'`,
  give an agent `pids=SHELL,TERMINAL` (the terminal is the shell's parent)
  and its folder, put the other window in front, and click the agent. The
  terminal often runs both windows from one process, so this also checks the
  choice by folder. `agentally-tray --raise PIDS FOLDER` does the same from
  SSH and says which window it chose. Stop the machine's own agentallyd
  first (`systemctl --user stop agentallyd`): an update dialog of its own
  can take the focus mid-test.
- After a reboot, the tray starts by itself (XDG autostart).
