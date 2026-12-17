#!/bin/sh
# Read-only checks of an installed agentally; run as `agentally check`. Sends
# nothing to the device beyond what agentallyd itself does.
here=$(cd "$(dirname "$0")" && pwd)
mac=0
[ "$(uname -s)" = Darwin ] && mac=1
fails=0
pass() { printf '  ok    %s\n' "$1"; }
fail() { printf '  FAIL  %s\n' "$1"; fails=$((fails + 1)); }
note() { printf '  --    %s\n' "$1"; }

echo "services"
if [ "$mac" = 1 ]; then
    app=$(cd "$here/../.." && pwd)
    agentally="$app/Contents/MacOS/agentally"
    running() { launchctl print "gui/$(id -u)/io.github.jacob-huang.$1" 2>/dev/null | grep -q "state = running"; }
    voice_set_up() { [ -f "$HOME/Library/LaunchAgents/io.github.jacob-huang.agentally-whisper.plist" ]; }
else
    agentally=/usr/bin/agentally
    running() { systemctl --user is-active -q "$(echo "$1" | sed 's/^agentally$/agentallyd/')"; }
    voice_set_up() { systemctl --user is-enabled -q agentally-whisper 2>/dev/null; }
fi
if running agentally; then pass "agentallyd running"; else fail "agentallyd not running"; fi
if ! voice_set_up; then
    note "speech-to-text not set up (agentally setup)"
elif running agentally-whisper; then
    pass "speech-to-text server running"
else
    fail "speech-to-text server not running"
fi
if [ "$mac" = 1 ]; then
    if running agentally-menubar; then
        pass "menu bar indicator running"
    else
        note "menu bar indicator not running (hidden until the next login, or: agentally update)"
    fi
    if codesign --verify --strict "$app" 2>/dev/null; then pass "Agentally.app signature"; else fail "the signature of $app is broken; install agentally again"; fi
else
    # A rule in /etc overrides the packaged one with the same name.
    if [ ! -f /etc/udev/rules.d/70-agentally.rules ]; then
        pass "udev rule"
    elif cmp -s /etc/udev/rules.d/70-agentally.rules /usr/lib/udev/rules.d/70-agentally.rules; then
        pass "udev rule (also in /etc/udev/rules.d, the same)"
    else
        fail "/etc/udev/rules.d/70-agentally.rules overrides the packaged udev rule and differs; remove it"
    fi
    # An old script install's copy under the name before 0.3.0.
    [ ! -f /etc/udev/rules.d/70-vibekey.rules ] || note "/etc/udev/rules.d/70-vibekey.rules is left from an old install; remove it"
fi

if [ "$mac" = 0 ] && [ -x /usr/bin/gnome-extensions ] && [ "${XDG_CURRENT_DESKTOP#*GNOME}" != "${XDG_CURRENT_DESKTOP:-}" ]; then
    uuid=agentally@agentally
    state=$(LC_ALL=C /usr/bin/gnome-extensions info "$uuid" 2>/dev/null | sed -n 's/^ *State: *//p')
    case "$state" in
        ACTIVE) pass "GNOME extension (top-bar indicator, per-application profiles)" ;;
        "") note "GNOME extension not loaded yet: log out and back in once" ;;
        ERROR|"OUT OF DATE") fail "GNOME extension: $state (gnome-extensions info $uuid)" ;;
        *) note "GNOME extension is off, so per-application profiles do nothing; agentally setup turns it on" ;;
    esac
fi

if [ "$mac" = 0 ] && command -v agentally-tray >/dev/null && [ -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ] \
    && [ "${XDG_CURRENT_DESKTOP#*GNOME}" = "${XDG_CURRENT_DESKTOP:-}" ]; then
    if pgrep -u "$(id -u)" -x agentally-tray >/dev/null; then
        pass "tray icons running"
    else
        if [ -n "${SWAYSOCK:-}" ]; then
            note "tray icons not running: Sway needs \`exec agentally-tray\` in ~/.config/sway/config"
        elif [ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]; then
            note "tray icons not running: Hyprland needs \`exec-once = agentally-tray\` in ~/.config/hypr/hyprland.conf"
        else
            note "tray icons not running (hidden until the next login, or start agentally-tray)"
        fi
    fi
fi

# The keypad's own checks (receiver, key unit, input grab, key table) run
# when the AU05 is the active device, or when agentallyd does not say (an
# older one, which has only the AU05).
# Read from the status JSON's device id (the name is for people); a null or
# missing device is an older daemon.
is_au05() {
    j=$("$agentally" status --json 2>/dev/null | tr -d ' \n')
    case "$j" in
    *'"device":{"id":"'*) echo "$j" | grep -q '"device":{"id":"au05"' ;;
    *) true ;;
    esac
}

# Give a fresh daemon time to connect, read the key table and poll Orca.
for _ in 1 2 3 4 5 6 7 8 9 10; do
    s0=$("$agentally" status 2>/dev/null)
    is_au05 || break
    echo "$s0" | grep -q "key unit *online" && break
    sleep 1
done
sleep 6
st=$("$agentally" status 2>&1)

echo "config"
# The file as agentallyd would read it now; agentallyd keeps the last good
# one while this fails.
if out=$("$agentally" config check 2>&1); then
    pass "$out"
else
    fail "$(echo "$out" | head -1 | sed 's/^agentally: //'): not applied (agentally fix)"
fi

echo "device"
echo "$st" | grep -E "^update" | sed 's/^/  --    /'
echo "$st" | grep -E "^device: " | sed 's/^/  --    /'
if ! is_au05; then
    :
elif echo "$st" | grep -q "receiver *connected"; then
    pass "receiver connected"
else
    # Plugged in elsewhere (a KVM switch) is not a fault of the install.
    note "$(echo "$st" | grep -E '^receiver' | sed 's/^receiver */receiver /'); plug it in and run this again for the full check"
fi
if ka=$(echo "$st" | grep -E "^key actions"); then
    fail "$(echo "$ka" | sed 's/^key actions *//')"
else
    pass "key actions ready"
fi

if is_au05 && echo "$st" | grep -q "receiver *connected"; then
    if echo "$st" | grep -q "key unit *online"; then pass "key unit online"; else fail "key unit offline (press a key to wake it)"; fi
    if echo "$st" | grep -q "vendor mode"; then
        pass "vendor mode"
    elif echo "$st" | grep -q "handed back to firmware"; then
        note "handed back to the firmware after idle (normal); press a key, then re-run for the full check"
    else
        fail "not in vendor mode"
    fi
    echo "$st" | grep -E "^battery" | sed 's/^/  --    /'
    if echo "$st" | grep -q "input devices *held"; then
        pass "input devices held"
    else
        fail "input devices not held: $(echo "$st" | grep 'input devices' | sed 's/^input devices *//')"
    fi

    echo "key table"
    if keys=$("$agentally" keys 2>&1); then
        pass "read from the device"
        echo "$keys" | grep -E "^  (top|middle|bottom|knob)" | sed 's/^/        /'
    else
        fail "$keys"
    fi
fi

# The log since the daemon's last start.
if [ "$mac" = 1 ]; then
    jl=$(awk '/^([0-9-]+ [0-9:]+ )?listening on /{s=""} {s=s $0 "\n"} END{printf "%s", s}' "$HOME/Library/Logs/agentally/agentallyd.log" 2>/dev/null)
else
    jl=$(journalctl --user -u agentallyd --since "$(systemctl --user show agentallyd -p ActiveEnterTimestamp --value)" --no-pager 2>/dev/null)
fi

echo "orca"
last_orca=$(echo "$jl" | grep -E "orca: (cannot read agent states|polling agent states again|no Orca CLI known)" | tail -1)
if echo "$last_orca" | grep -q "no Orca CLI known"; then
    note "no Orca found: set orca.cli if it is installed elsewhere"
elif echo "$last_orca" | grep -q "cannot read agent states"; then
    note "polling failed: $(echo "$last_orca" | sed 's/.*(\(.*\)); retrying.*/\1/')"
    note "(expected if Orca is not running)"
else
    # Column 3 is who reported it: orca, or claude/orca for Orca's view of one.
    n=$("$agentally" sessions 2>/dev/null | awk '$3 ~ /(^|\/)orca$/' | wc -l | tr -d ' ')
    if [ "$n" -gt 0 ]; then
        pass "polling; $n agent(s) from Orca"
    else
        note "no agents from Orca yet (all reported by hooks, none open, or not polled yet)"
    fi
fi

echo "agent hooks"
# Installed, and reporting: each agent's last hook run, and the agents
# agentallyd saw work without a word from their hooks.
"$agentally" hooks status --check
fails=$((fails + $?))

echo "voice"
echo "$st" | grep -E "^voice delivery" | sed 's/^/  --    /'
if voice_set_up; then
    if curl -s -m 5 -o /dev/null -w '%{http_code}' http://127.0.0.1:8178/ | grep -q 200; then
        pass "speech-to-text server answers"
    else
        fail "speech-to-text server not answering on 8178"
    fi
fi
errs=$(echo "$st" | grep -E "^(voice error|config )" | grep -i error)
if [ -n "$errs" ]; then echo "$errs" | sed 's/^/  FAIL  /'; fails=$((fails + 1)); fi

echo "log since start"
echo "$jl" | grep -E "holding the standard|cannot hold|standard interface not|key actions disabled|config not applied|Ulanzi Studio" | sed 's/^.*agentallyd\[[0-9]*\]: //; s/^/        /'

echo
if [ "$fails" -eq 0 ]; then
    echo "all checks passed"
else
    echo "$fails check(s) failed"
    echo "To find the cause and fix it with your coding agent: agentally fix"
fi
exit "$fails"
