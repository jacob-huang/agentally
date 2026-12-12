#!/bin/sh
# Set vibekey up for the current user; run as `vibekey setup`. Safe to run
# again: every step replaces or skips what is already there.
#   vibekey setup [--no-voice] [--no-hooks] [--no-gnome] [--model NAME]
#
# 1. start the daemon (and remove copies left by the old script installs); on a
#    Mac, wait until the user has allowed Vibekey under Accessibility
# 2. Claude Code and Codex hooks and the pi extension (agent state -> LEDs), where installed
# 3. GNOME Shell focus extension (per-application profiles), on GNOME
# 4. local speech-to-text: downloads a whisper model (small.en, ~490 MB)
# 5. checks
set -eu
voice=1 hooks=1 gnome=1 model=
while [ $# -gt 0 ]; do
    case "$1" in
        --no-voice) voice=0 ;;
        --no-hooks) hooks=0 ;;
        --no-gnome) gnome=0 ;;
        --model) [ $# -ge 2 ] || { echo "--model needs a name" >&2; exit 2; }; model=$2; shift ;;
        -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
        *) echo "unknown option $1 (see --help)" >&2; exit 2 ;;
    esac
    shift
done
case "$model" in *[!A-Za-z0-9._-]*) echo "not a model name: $model" >&2; exit 2 ;; esac
[ "$(id -u)" -ne 0 ] || { echo "run as your desktop user, not root" >&2; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
mac=0
[ "$(uname -s)" = Darwin ] && mac=1
share="$HOME/.local/share/vibekey"
step() { printf '\n== %s\n' "$1"; }

if [ "$mac" = 1 ]; then
    app=$(cd "$here/../.." && pwd)
    vibekey="$app/Contents/MacOS/vibekey"
    domain="gui/$(id -u)"
    label=io.github.jacob-huang.vibekey-whisper
    agent="$HOME/Library/LaunchAgents/$label.plist"
    [ -n "$model" ] || model=$(sed -n 's#.*/ggml-\(.*\)\.bin</string>.*#\1#p' "$agent" 2>/dev/null | head -1)
else
    vibekey=/usr/bin/vibekey
    units="$HOME/.config/systemd/user"
    conf="$units/vibekey-whisper.service.d/vibekey.conf"
    [ -n "$model" ] || model=$(cat "$conf" "$units/vibekey-whisper.service" 2>/dev/null | sed -n 's/^Environment=MODEL=//p' | head -1)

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
    for b in vibekeyd vibekey; do
        [ ! -f "$HOME/.local/bin/$b" ] || { rm -f "$HOME/.local/bin/$b"; echo "removed the old ~/.local/bin/$b"; }
    done
    systemctl --user daemon-reload
    # Per user: the package does not start it for accounts that never ran this.
    systemctl --user enable -q vibekeyd.service
    systemctl --user restart vibekeyd.service
    echo "running; starts at login"
fi

# Whether key actions work: vibekeyd answers and reports no missing permission.
allowed() { st=$("$vibekey" status 2>/dev/null) && ! echo "$st" | grep -q "^key actions"; }
if [ "$mac" = 1 ]; then
    sleep 2 # the daemon was just started
    if "$vibekey" status 2>/dev/null | grep -q "^key actions"; then
        step "permission"
        echo "Turn Vibekey on in System Settings > Privacy & Security > Accessibility"
        echo "(macOS 27: Device Control and Data Access). Setup goes on meanwhile."
        [ ! -t 1 ] || open "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility" || true
    fi
fi

if [ "$hooks" = 1 ] && [ -d "$HOME/.claude" ]; then
    step "Claude Code hooks"
    "$vibekey" hooks install claude
fi

if [ "$hooks" = 1 ] && [ -d "${CODEX_HOME:-$HOME/.codex}" ]; then
    step "Codex hooks"
    "$vibekey" hooks install codex
fi

if [ "$hooks" = 1 ] && [ -d "${PI_CODING_AGENT_DIR:-$HOME/.pi/agent}" ]; then
    step "pi extension"
    "$vibekey" hooks install pi
fi

if [ "$mac" = 0 ] && [ "$gnome" = 1 ] && command -v gnome-shell >/dev/null; then
    step "GNOME Shell focus extension"
    uuid=vibekey-focus@vibekey
    rm -rf "${XDG_DATA_HOME:-$HOME/.local/share}/gnome-shell/extensions/$uuid"
    # The system's own tools: a gsettings from Homebrew or Conda writes to a
    # private file that GNOME never reads.
    gsettings() { env -u GSETTINGS_BACKEND /usr/bin/gsettings "$@"; }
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
        mkdir -p "$HOME/Library/Logs/vibekey" "$HOME/Library/LaunchAgents"
        sed -e "s#@APP@#$app#" -e "s#@MODEL@#$file#" -e "s#@LOG@#$HOME/Library/Logs/vibekey/whisper.log#" "$here/whisper.plist" > "$agent"
        launchctl bootout "$domain/$label" 2>/dev/null && sleep 2 || true
        launchctl bootstrap "$domain" "$agent"
    else
        # Half the logical CPUs (the physical cores on most machines), 2 to 8.
        threads=$(( $(nproc) / 2 ))
        [ "$threads" -ge 2 ] || threads=2
        [ "$threads" -le 8 ] || threads=8
        mkdir -p "$(dirname "$conf")"
        printf '[Service]\nEnvironment=MODEL=%s\nEnvironment=THREADS=%s\n' "$model" "$threads" > "$conf"
        systemctl --user daemon-reload
        systemctl --user enable -q vibekey-whisper.service
        systemctl --user restart vibekey-whisper.service
    fi
    for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
        curl -s -m 2 -o /dev/null http://127.0.0.1:8178/ && { echo "running on this machine only (127.0.0.1:8178)"; break; }
        sleep 1
    done
    [ ! -d "$HOME/.local/src/whisper.cpp" ] || echo "no longer needed, delete if you like: ~/.local/src/whisper.cpp"
fi

if [ "$mac" = 1 ] && "$vibekey" status 2>/dev/null | grep -q "^key actions"; then
    step "waiting for the permission"
    echo "Turn Vibekey on under Accessibility; vibekeyd then restarts by itself."
    n=0
    while ! allowed && [ "$n" -lt "${VIBEKEY_WAIT_S:-300}" ]; do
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
"$here/check.sh"
