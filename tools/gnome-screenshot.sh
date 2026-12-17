#!/bin/bash
# The README's screenshot (docs/screenshots/linux-gnome.png): the GNOME top
# bar and the extension's open menu, from this tree, with four made-up
# agents. Runs its own headless GNOME Shell on a private D-Bus session, so
# nothing from the real desktop shows; the daemon's status, the agents and
# the coding-agent choices are all made up, so it needs no agentallyd.
#
#   tools/gnome-screenshot.sh [SUBMENU] [OUT.png]
#
# SUBMENU is the submenu shown open: device (default, the README's),
# dictation, agent or none. `device` also makes up a second device (the Siri
# Remote, active; the keypad set up but not connected), so the header names
# it and the Device submenu shows. OUT defaults to docs/screenshots/linux-gnome.png.
# Needs gnome-shell, gdbus, dbus-run-session and python3 with PIL; optipng
# makes the file smaller when present.
set -euo pipefail

if [ -z "${AGENTALLY_SHOT_DIR:-}" ]; then
    repo=$(cd "$(dirname "$0")/.." && pwd)
    submenu=${1:-device}
    out=$(realpath -m "${2:-$repo/docs/screenshots/linux-gnome.png}")
    case $submenu in dictation|agent|device|none) ;; *) sed -n '9,14p' "$0"; exit 2 ;; esac
    version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$repo/Cargo.toml" | head -1)
    S=$(mktemp -d)
    trap 'rm -rf "$S"' EXIT
    # The extension from this tree, and one that lets Shell.Eval run.
    mkdir -p "$S/data/gnome-shell/extensions/harness@local"
    cp -r "$repo/packaging/gnome-shell/agentally@agentally" "$S/data/gnome-shell/extensions/"
    printf '%s' '{"uuid": "harness@local", "name": "test harness", "description": "test only", "shell-version": ["45", "46", "47", "48", "49", "50"]}' \
        > "$S/data/gnome-shell/extensions/harness@local/metadata.json"
    printf '%s\n' "import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';" \
        "export default class H extends Extension { enable() { global.context.unsafe_mode = true; } disable() {} }" \
        > "$S/data/gnome-shell/extensions/harness@local/extension.js"
    # The session's services are chatty; their log is shown only on failure.
    AGENTALLY_SHOT_DIR=$S AGENTALLY_SHOT_VERSION=$version AGENTALLY_SHOT_SUBMENU=$submenu \
        timeout 120 dbus-run-session -- "$0" > "$S/session.log" 2>&1 \
        || { grep -v '^dbus-daemon' "$S/session.log" | tail -20 >&2; exit 1; }
    cat "$S/items"
    python3 -I - "$S/screen.png" "$S/extents" "$out" <<'PY'
import json, sys
from PIL import Image
screen, extents, out = sys.argv[1:]
x, y, w, h = json.load(open(extents))
img = Image.open(screen).convert("RGB")
# The menu with a margin, from the top of the screen so the bar shows.
img.crop((max(0, round(x) - 12), 0, img.width, min(img.height, round(y + h) + 12))).save(out)
print(f"{out}: {img.width - max(0, round(x) - 12)} x {min(img.height, round(y + h) + 12)}")
PY
    if command -v optipng >/dev/null; then optipng -quiet -o5 "$out"; fi
    exit 0
fi

# Inside the private D-Bus session.
S=$AGENTALLY_SHOT_DIR
export GSETTINGS_BACKEND=memory XDG_DATA_HOME=$S/data XDG_STATE_HOME=$S/state
gnome-shell --headless --wayland --no-x11 --virtual-monitor 1280x1080 \
    --wayland-display agentally-shot-0 > "$S/shell.log" 2>&1 &
pid=$!
trap 'kill $pid 2>/dev/null; wait $pid 2>/dev/null || true' EXIT
ext() { gdbus call --session --dest org.gnome.Shell.Extensions --object-path /org/gnome/Shell/Extensions \
    --method "org.gnome.Shell.Extensions.$1" "${@:2}" >/dev/null; }
ev() {
    local r
    r=$(gdbus call --session --dest org.gnome.Shell --object-path /org/gnome/Shell --method org.gnome.Shell.Eval "$1")
    case $r in "(true, "*) ;; *) echo "gnome-screenshot.sh: Eval failed: $r" >&2; exit 1 ;; esac
    printf '%s\n' "$r"
}
for _ in $(seq 1 60); do ext ListExtensions 2>/dev/null && break; sleep 0.5; done
ext EnableExtension harness@local
ext EnableExtension agentally@agentally
sleep 5

I="Main.panel.statusArea['agentally@agentally']"
ev "$I ? 'ok' : (() => { throw new Error('the extension did not start') })()" >/dev/null
SESSIONS='[
 {"n":1,"mark":"1","agent":"claude","source":"claude","id":"a","state":"waiting","cwd":"/p/web-shop","orca":"t1","updated_ms_ago":120000},
 {"n":2,"mark":"2","agent":"codex","source":"codex","id":"b","state":"working","cwd":"/p/api-server","orca":"t2","updated_ms_ago":300000},
 {"n":3,"mark":"3","agent":"claude","source":"claude","id":"c","state":"done","cwd":"/p/docs-site","updated_ms_ago":720000},
 {"n":4,"mark":"4","agent":"pi","source":"pi","id":"d","state":"working","cwd":"/p/data-pipeline","updated_ms_ago":60000}]'
STATUS="{\"connected\": true, \"daemon\": \"$AGENTALLY_SHOT_VERSION\", \"agent_state\": \"waiting\",
 \"battery\": {\"millivolts\": 4000, \"percent\": 80, \"charging\": false}, \"update\": null, \"problems\": [],
 \"voice_deliver\": \"type\", \"voice_deliver_switched\": false"
if [ "$AGENTALLY_SHOT_SUBMENU" = device ]; then
    STATUS="$STATUS, \"device\": {\"id\": \"siri_remote\", \"name\": \"Apple TV Siri Remote\",
 \"controls\": [], \"lights\": false, \"battery\": true, \"settings\": false, \"automatic\": false},
 \"devices\": [{\"id\": \"au05\", \"name\": \"Ulanzi Vibekey AU05\", \"supported\": true, \"set_up\": true, \"present\": false, \"active\": false},
 {\"id\": \"siri_remote\", \"name\": \"Apple TV Siri Remote\", \"supported\": true, \"set_up\": true, \"present\": true, \"active\": true}]"
fi
STATUS="$STATUS}"
AGENTS='[{"id":"claude","name":"Claude Code","picked":true},{"id":"codex","name":"Codex"},{"id":"pi","name":"pi"}]'
# Made-up state in place of the daemon's and the CLI's, kept on every render.
ev "const i = $I; const r = i._render.bind(i);
    i._refresh = () => {}; i._refreshAgents = async () => {};
    i._menuVersion = '$AGENTALLY_SHOT_VERSION';
    i._render = () => { i._running = true; i._status = $STATUS; i._list = $SESSIONS; r(); };
    i._agents = $AGENTS; i._renderAgents(); i._render(); 'ok'" >/dev/null
ev "$I.menu.open(false); 'open'" >/dev/null
sleep 2
case $AGENTALLY_SHOT_SUBMENU in
    dictation) ev "$I._dictation.setSubmenuShown(true); 'ok'" >/dev/null ;;
    agent) ev "$I._agentMenu.setSubmenuShown(true); 'ok'" >/dev/null ;;
    device) ev "$I._deviceMenu.setSubmenuShown(true); 'ok'" >/dev/null ;;
esac
sleep 1
ev "$I.menu._getMenuItems().filter(i => i.visible).map(i => i.label ? i.label.text : '—').join(' | ')" \
    | sed "s/^(true, '\"//; s/\"')\$//" > "$S/items"
ev "const a = $I.menu.actor; const [x, y] = a.get_transformed_position(); const [w, h] = a.get_transformed_size(); JSON.stringify([x, y, w, h])" \
    | sed "s/^(true, '\"//; s/\"')\$//" > "$S/extents"
gdbus call --session --dest org.gnome.Shell.Screenshot --object-path /org/gnome/Shell/Screenshot \
    --method org.gnome.Shell.Screenshot.Screenshot false false "$S/screen.png" >/dev/null
