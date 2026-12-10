#!/bin/sh
# Read-only checks after an install on macOS: login agents, signature,
# receiver, key actions, key table, Orca polling and voice. Sends nothing to
# the device beyond what vibekeyd itself does.
#   packaging/macos/check.sh
app="$HOME/Applications/Vibekey.app"
vibekey="$app/Contents/MacOS/vibekey"
log="$HOME/Library/Logs/vibekey/vibekeyd.log"
domain="gui/$(id -u)"
fails=0
pass() { printf '  ok    %s\n' "$1"; }
fail() { printf '  FAIL  %s\n' "$1"; fails=$((fails + 1)); }
note() { printf '  --    %s\n' "$1"; }

echo "services"
for l in vibekey vibekey-whisper; do
    if launchctl print "$domain/io.github.jacob-huang.$l" 2>/dev/null | grep -q "state = running"; then
        pass "$l running"
    else
        fail "$l not running"
    fi
done
if codesign --verify --strict "$app" 2>/dev/null; then pass "Vibekey.app signature"; else fail "Vibekey.app missing or its signature is broken; run packaging/macos/install.sh"; fi

# Give a fresh daemon time to connect, read the key table and poll Orca.
for _ in 1 2 3 4 5 6 7 8 9 10; do
    "$vibekey" status 2>/dev/null | grep -q "key unit *online" && break
    sleep 1
done
sleep 6
st=$("$vibekey" status 2>&1)

echo "device"
if echo "$st" | grep -q "receiver *connected"; then
    pass "receiver connected"
else
    fail "$(echo "$st" | grep -E '^receiver' | sed 's/^receiver */receiver /')"
fi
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
if ka=$(echo "$st" | grep -E "^key actions"); then
    fail "$(echo "$ka" | sed 's/^key actions *//')"
else
    pass "key actions ready"
fi

echo "key table"
if keys=$("$vibekey" keys 2>&1); then
    pass "read from the device"
    echo "$keys" | grep -E "^  (top|middle|bottom|knob)" | sed 's/^/        /'
else
    fail "$keys"
fi

# The log has no timestamps and is kept across restarts: look from the last start.
jl=$(awk '/^listening on /{s=""} {s=s $0 "\n"} END{printf "%s", s}' "$log" 2>/dev/null)

echo "orca"
last_orca=$(echo "$jl" | grep -E "orca: (cannot read agent states|polling agent states again|no Orca CLI known)" | tail -1)
if echo "$last_orca" | grep -q "no Orca CLI known"; then
    note "no Orca app found: set orca.cli if it is installed elsewhere"
elif echo "$last_orca" | grep -q "cannot read agent states"; then
    note "polling failed: $(echo "$last_orca" | sed 's/.*(\(.*\)); retrying.*/\1/')"
    note "(expected if Orca is not running)"
else
    n=$("$vibekey" sessions 2>/dev/null | awk '$2 == "orca"' | wc -l | tr -d ' ')
    if [ "$n" -gt 0 ]; then
        pass "polling; $n agent(s) from Orca"
    else
        note "no agents from Orca yet (all reported by hooks, none open, or not polled yet)"
    fi
fi

echo "voice"
echo "$st" | grep -E "^voice delivery" | sed 's/^/  --    /'
if curl -s -m 5 -o /dev/null -w '%{http_code}' http://127.0.0.1:8178/ | grep -q 200; then
    pass "whisper server answers"
else
    fail "whisper server not answering on 8178 (packaging/macos/whisper-setup.sh installs it)"
fi
errs=$(echo "$st" | grep -E "^(voice error|config )" | grep -i error)
if [ -n "$errs" ]; then echo "$errs" | sed 's/^/  FAIL  /'; fails=$((fails + 1)); fi

echo "log since start"
echo "$jl" | grep -E "holding the standard|cannot hold|key actions disabled|config not applied|Ulanzi Studio" | sed 's/^/        /'

echo
if [ "$fails" -eq 0 ]; then echo "all checks passed"; else echo "$fails check(s) failed"; fi
exit "$fails"
