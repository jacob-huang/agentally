#!/bin/sh
# Set agentally up for the current user; run as `agentally setup`. Safe to run
# again: every step replaces or skips what is already there.
#   agentally setup [--no-voice] [--no-hooks] [--no-gnome] [--model NAME]
#
# 1. start the daemon (and remove copies left by the old script installs); on a
#    Mac, wait until the user has allowed Agentally under Accessibility
# 2. hooks or plugins for each supported agent installed (agent state -> LEDs)
# 3. GNOME Shell focus extension (per-application profiles), on GNOME
# 4. local speech-to-text: downloads a whisper model (small.en, ~490 MB)
# 5. checks, then (at a terminal) a press on the keypad; anything that fails
#    goes to your coding agent (`agentally fix`) if you say so, and on a first
#    setup it can help you make the keys yours (`agentally config agent`)
set -eu
voice=1 hooks=1 gnome=1 model=
while [ $# -gt 0 ]; do
    case "$1" in
        --no-voice) voice=0 ;;
        --no-hooks) hooks=0 ;;
        --no-gnome) gnome=0 ;;
        --model) [ $# -ge 2 ] || { echo "--model needs a name" >&2; exit 2; }; model=$2; shift ;;
        -h|--help) sed -n '2,13p' "$0"; exit 0 ;;
        *) echo "unknown option $1 (see --help)" >&2; exit 2 ;;
    esac
    shift
done
case "$model" in *[!A-Za-z0-9._-]*) echo "not a model name: $model" >&2; exit 2 ;; esac
[ "$(id -u)" -ne 0 ] || { echo "run as your desktop user, not root" >&2; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
mac=0
[ "$(uname -s)" = Darwin ] && mac=1
share="$HOME/.local/share/agentally"
step() { printf '\n== %s\n' "$1"; }

if [ "$mac" = 1 ]; then
    app=$(cd "$here/../.." && pwd)
    agentally="$app/Contents/MacOS/agentally"
    domain="gui/$(id -u)"
    label=io.github.jacob-huang.agentally-whisper
    agent="$HOME/Library/LaunchAgents/$label.plist"
    [ -n "$model" ] || model=$(sed -n 's#.*/ggml-\(.*\)\.bin</string>.*#\1#p' "$agent" 2>/dev/null | head -1)
else
    agentally=/usr/bin/agentally
    units="$HOME/.config/systemd/user"
    conf="$units/agentally-whisper.service.d/agentally.conf"
    [ -n "$model" ] || model=$(cat "$conf" "$units/agentally-whisper.service" "$units/vibekey-whisper.service.d/vibekey.conf" 2>/dev/null | sed -n 's/^Environment=MODEL=//p' | head -1)

    step "daemon"
    # The old script install put its own copies here; they would win over the
    # package's.
    for u in vibekeyd vibekey-whisper; do
        if [ -f "$units/$u.service" ] && grep -q "ibe Key\|vibekey" "$units/$u.service"; then
            systemctl --user disable --now "$u.service" 2>/dev/null || true
            rm -f "$units/$u.service"
            echo "removed the old $units/$u.service"
        fi
    done
    # Left by vibekey before 0.3.0 if the package did not carry them over.
    for u in vibekeyd vibekey-whisper; do
        if [ -L "$units/default.target.wants/$u.service" ]; then
            rm -f "$units/default.target.wants/$u.service"
            echo "removed the old $u.service link"
        fi
    done
    if [ -d "$units/vibekey-whisper.service.d" ]; then
        rm -rf "$units/vibekey-whisper.service.d"
        echo "removed the old vibekey-whisper.service.d"
    fi
    for b in vibekeyd vibekey; do
        [ ! -f "$HOME/.local/bin/$b" ] || { rm -f "$HOME/.local/bin/$b"; echo "removed the old ~/.local/bin/$b"; }
    done
    systemctl --user daemon-reload
    # Per user: the package does not start it for accounts that never ran this.
    systemctl --user enable -q agentallyd.service
    systemctl --user restart agentallyd.service
    echo "running; starts at login"
fi

# Whether key actions work: agentallyd answers and reports no missing permission.
allowed() { st=$("$agentally" status 2>/dev/null) && ! echo "$st" | grep -q "^key actions"; }
if [ "$mac" = 1 ]; then
    sleep 2 # the daemon was just started
    if "$agentally" status 2>/dev/null | grep -q "^key actions"; then
        step "permission"
        echo "Turn Agentally on in System Settings > Privacy & Security > Accessibility"
        echo "(macOS 27: Device Control and Data Access). Setup goes on meanwhile."
        [ ! -t 1 ] || open "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility" || true
    fi
fi

if [ "$hooks" = 1 ]; then
    # One line per agent installed for this user. Not "$agent": on macOS
    # that is the speech-to-text launch agent's file, written below.
    for name in $("$agentally" hooks status | cut -d' ' -f1); do
        case "$name" in
            claude) step "Claude Code hooks" ;;
            codex) step "Codex hooks" ;;
            pi) step "pi extension" ;;
            gemini) step "Gemini CLI hooks" ;;
            qwen) step "Qwen Code hooks" ;;
            droid) step "Factory Droid hooks" ;;
            copilot) step "Copilot CLI hooks" ;;
            opencode) step "opencode plugin" ;;
            *) step "$name hooks" ;;
        esac
        # One agent's trouble (an unreadable settings file, an opencode too
        # old for the plugin) does not stop the others.
        "$agentally" hooks install "$name" || echo "(left out; setup goes on)"
    done
fi

if [ "$mac" = 0 ] && [ "$gnome" = 1 ] && command -v gnome-shell >/dev/null; then
    step "GNOME Shell focus extension"
    uuid=agentally@agentally
    old=vibekey-focus@vibekey # its name before 0.3.0
    rm -rf "${XDG_DATA_HOME:-$HOME/.local/share}/gnome-shell/extensions/$uuid" \
        "${XDG_DATA_HOME:-$HOME/.local/share}/gnome-shell/extensions/$old"
    # The system's own tools: a gsettings from Homebrew or Conda writes to a
    # private file that GNOME never reads.
    gsettings() { env -u GSETTINGS_BACKEND /usr/bin/gsettings "$@"; }
    cur=$(gsettings get org.gnome.shell enabled-extensions 2>/dev/null || true)
    case "$cur" in
        *"'$old'"*)
            gsettings set org.gnome.shell enabled-extensions "$(echo "$cur" | sed "s/, '$old'//; s/'$old', //; s/'$old'//")"
            echo "removed the old $old from the enabled extensions" ;;
    esac
    if /usr/bin/gnome-extensions enable "$uuid" 2>/dev/null; then
        echo "enabled"
    else
        # GNOME Shell on Wayland only discovers new extensions at login. Mark
        # it enabled now so it starts then.
        cur=$(gsettings get org.gnome.shell enabled-extensions 2>/dev/null || echo unknown)
        case "$cur" in
            unknown) echo "no GNOME settings here; skipped" ;;
            *"'$uuid'"*) echo "enabled; starts at the next login" ;;
            "@as []") gsettings set org.gnome.shell enabled-extensions "['$uuid']"; echo "log out and back in once to start it" ;;
            *) gsettings set org.gnome.shell enabled-extensions "$(echo "$cur" | sed "s/]\$/, '$uuid']/")"; echo "log out and back in once to start it" ;;
        esac
    fi
fi

# Tray icons on other desktops start at login (/etc/xdg/autostart); start
# them now too. GNOME has the extension instead.
if [ "$mac" = 0 ] && command -v agentally-tray >/dev/null && [ -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ] \
    && [ "${XDG_CURRENT_DESKTOP#*GNOME}" = "${XDG_CURRENT_DESKTOP:-}" ]; then
    step "tray icons"
    if pgrep -u "$(id -u)" -x agentally-tray >/dev/null; then
        echo "running"
    else
        (setsid agentally-tray >/dev/null 2>&1 &)
        echo "started"
    fi
    # These compositors skip /etc/xdg/autostart: one line in their config.
    if [ -n "${SWAYSOCK:-}" ] && ! grep -qs agentally-tray "${XDG_CONFIG_HOME:-$HOME/.config}/sway/config"; then
        echo "to start it at login, add to ~/.config/sway/config:  exec agentally-tray"
    elif [ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ] && ! grep -qs agentally-tray "${XDG_CONFIG_HOME:-$HOME/.config}/hypr/hyprland.conf"; then
        echo "to start it at login, add to ~/.config/hypr/hyprland.conf:  exec-once = agentally-tray"
    fi
fi

if [ "$voice" = 1 ]; then
    model=${model:-small.en}
    step "speech-to-text ($model)"
    file="$share/models/ggml-$model.bin"
    if [ ! -s "$file" ]; then
        mkdir -p "$share/models"
        curl -fL --progress-bar -o "$file.part" "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-$model.bin"
        mv "$file.part" "$file"
    fi
    if [ "$mac" = 1 ]; then
        mkdir -p "$HOME/Library/Logs/agentally" "$HOME/Library/LaunchAgents"
        sed -e "s#@APP@#$app#" -e "s#@MODEL@#$file#" -e "s#@LOG@#$HOME/Library/Logs/agentally/whisper.log#" "$here/whisper.plist" > "$agent"
        # bootout returns at once, but the service stays loaded until the
        # server exits (seconds while it loads its model; launchd kills it
        # after 20), and a bootstrap before then fails with "5: Input/output
        # error".
        if launchctl print "$domain/$label" >/dev/null 2>&1; then
            launchctl bootout "$domain/$label" 2>/dev/null || true
            for _ in $(seq 1 25); do
                launchctl print "$domain/$label" >/dev/null 2>&1 || break
                sleep 1
            done
        fi
        launchctl bootstrap "$domain" "$agent"
    else
        # Half the logical CPUs (the physical cores on most machines), 2 to 8.
        threads=$(( $(nproc) / 2 ))
        [ "$threads" -ge 2 ] || threads=2
        [ "$threads" -le 8 ] || threads=8
        mkdir -p "$(dirname "$conf")"
        printf '[Service]\nEnvironment=MODEL=%s\nEnvironment=THREADS=%s\n' "$model" "$threads" > "$conf"
        systemctl --user daemon-reload
        # reenable: one set up before 0.3.17 was wanted at login, not by agentallyd.
        systemctl --user reenable -q agentally-whisper.service
        systemctl --user restart agentally-whisper.service
    fi
    for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
        curl -s -m 2 -o /dev/null http://127.0.0.1:8178/ && { echo "running on this machine only (127.0.0.1:8178)"; break; }
        sleep 1
    done
    [ ! -d "$HOME/.local/src/whisper.cpp" ] || echo "no longer needed, delete if you like: ~/.local/src/whisper.cpp"
fi

if [ "$mac" = 1 ] && "$agentally" status 2>/dev/null | grep -q "^key actions"; then
    step "waiting for the permission"
    echo "Turn Agentally on under Accessibility; agentallyd then restarts by itself."
    n=0
    while ! allowed && [ "$n" -lt "${AGENTALLY_WAIT_S:-300}" ]; do
        sleep 2
        n=$((n + 2))
    done
    if allowed; then
        echo "allowed"
        sleep 5 # let it open the receiver again
    else
        echo "not allowed yet; key actions start once it is"
    fi
fi

step "checks"
[ "$mac" = 0 ] || echo "macOS asks for the microphone at the first dictation; allow it."
checks=0
"$here/check.sh" || checks=$?

# Questions only with a person at a terminal. The installer runs this with
# its own script on stdin, so they read /dev/tty.
asks=0
if [ -t 1 ] && { : </dev/tty; } 2>/dev/null; then asks=1; fi
# ask_yes QUESTION: Enter or y means yes.
ask_yes() {
    printf '%s [Y/n] ' "$1"
    read -r answer </dev/tty || answer=n
    case "$answer" in ""|[yY]*) return 0 ;; *) return 1 ;; esac
}

pressed=
if [ "$asks" = 1 ]; then
    step "keypad"
    rc=0
    "$agentally" press-test || rc=$?
    case "$rc" in
        0) pressed=1 ;;
        1) checks=$((checks + 1)); pressed=0 ;;
    esac
fi

# The coding agent picked in the menus, or the first one found.
agent_name=$("$agentally" config agent --list --json 2>/dev/null | sed -n 's/.*"name":"\([^"]*\)","picked":true.*/\1/p')
first=0
"$agentally" config check --json 2>/dev/null | grep -q '"exists": false' && first=1

if [ "$checks" -gt 0 ] && [ "$asks" = 1 ] && [ -n "$agent_name" ]; then
    step "fix"
    echo "$agent_name can find the cause and fix it with you: it tells you what it"
    echo "found and what it would change, and changes nothing before your OK."
    if ask_yes "Open $agent_name for that now?"; then
        what="I just ran agentally setup and $checks check(s) failed."
        [ "$pressed" != 0 ] || what="$what The keypad press test got no press."
        exec "$agentally" fix "$what" </dev/tty
    fi
    echo "Later: agentally fix (or Fix with $agent_name in the menu)."
fi

step "make it yours"
if [ "$checks" -eq 0 ] && [ "$first" = 1 ] && [ "$asks" = 1 ] && [ -n "$agent_name" ]; then
    echo "$agent_name can set up the keys, knob, lights and voice with you: it lists"
    echo "what you can change and asks what you want."
    if ask_yes "Open $agent_name for that now?"; then
        exec "$agentally" config agent </dev/tty
    fi
    echo "Later: agentally config agent (or Configure with $agent_name in the menu)."
else
    echo "To change what the keys, knob and lights do, paste this into your coding agent"
    echo "and add what you want:"
    echo
    echo '    Run `agentally config guide` and help me set up my Ulanzi Vibekey AU05 keypad.'
fi
exit "$checks"
