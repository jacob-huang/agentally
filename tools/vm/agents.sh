#!/bin/sh
# Drives real coding agents in a test machine against fakemodel.py, to see
# which states their hooks give (see README.md here). Runs in the machine,
# from /tmp/ag (or $AGENTALLY_TEST_DIR), which holds agentally, agentallyd,
# fakemodel.py and this script.
#
#   agents.sh setup                  start a daemon of its own, the fake model
#                                    and a state recorder; point Qwen Code,
#                                    Gemini CLI and opencode at the fake model
#                                    (overwriting their settings) and install
#                                    their hooks
#   agents.sh start NAME CMD...      start an agent in tmux session NAME, in
#                                    ~/work/web-shop
#   agents.sh say NAME TEXT [WAIT]   type TEXT and Enter, wait (5 s), show the
#                                    screen
#   agents.sh key NAME KEY [WAIT]    send one tmux key (Enter, Escape, C-c, 1...)
#   agents.sh screen NAME            the screen's last lines
#   agents.sh logs                   state changes, hook events and daemon
#                                    lines so far
#   agents.sh clear                  empty the logs
#   agents.sh stop                   stop the agents and everything setup
#                                    started, and remove the hooks
set -u
D=${AGENTALLY_TEST_DIR:-/tmp/ag}
PORT=8765
WORK=$HOME/work/web-shop
AGENTS="qwen gemini opencode"
export AGENTALLY_SOCKET=$D/d.sock PATH=$HOME/.npm-global/bin:$HOME/oc2:$PATH
export OPENAI_API_KEY=x OPENAI_BASE_URL=http://127.0.0.1:$PORT/v1 OPENAI_MODEL=fake
export GEMINI_API_KEY=x GOOGLE_GEMINI_BASE_URL=http://127.0.0.1:$PORT

screen() { tmux capture-pane -p -t "$1" | grep -v '^[[:space:]]*$' | tail -n "${2:-14}"; }

# Start a command in the background, detached from SSH, and keep its PID.
spawn() {
    name=$1; shift
    setsid "$@" </dev/null >"$D/$name.out" 2>&1 &
    echo $! >"$D/$name.pid"
}

stop_all() {
    tmux kill-server 2>/dev/null
    # The machine's own daemon could pop up an update dialog mid-test.
    systemctl --user stop agentallyd 2>/dev/null
    for name in watch model daemon; do
        [ -f "$D/$name.pid" ] || continue
        pid=$(cat "$D/$name.pid")
        kill "$pid" 2>/dev/null
        # Wait for it: a daemon still exiting removes the new one's socket.
        i=0
        while kill -0 "$pid" 2>/dev/null && [ $i -lt 50 ]; do sleep 0.1; i=$((i + 1)); done
        rm -f "$D/$name.pid"
    done
}

# The hook commands go through `agents.sh hook`, which logs each payload.
hooks_through_us() {
    sed -i "s|$1' hook|$2' hook|" "$HOME/.qwen/settings.json" "$HOME/.gemini/settings.json" 2>/dev/null
    sed -i "s|\"$1\"|\"$2\"|" "$HOME/.config/opencode/plugins/agentally.js" 2>/dev/null
}

setup() {
    stop_all
    mkdir -p "$HOME/.qwen" "$HOME/.gemini" "$HOME/.config/opencode" "$WORK"
    : >"$D/empty.toml"
    spawn daemon "$D/agentallyd" --socket "$D/d.sock" --config "$D/empty.toml"
    spawn model python3 "$D/fakemodel.py" "$PORT" "$D/model.log"
    spawn watch sh "$0" watch
    cat >"$HOME/.qwen/settings.json" <<'EOF'
{"security": {"auth": {"selectedType": "openai"}}, "model": {"name": "fake"},
 "privacy": {"usageStatisticsEnabled": false}, "general": {"disableAutoUpdate": true}}
EOF
    cat >"$HOME/.gemini/settings.json" <<'EOF'
{"security": {"auth": {"selectedType": "gemini-api-key"}, "folderTrust": {"enabled": false}},
 "privacy": {"usageStatisticsEnabled": false}, "general": {"disableAutoUpdate": true},
 "ui": {"theme": "Default"}}
EOF
    cat >"$HOME/.config/opencode/opencode.json" <<EOF
{"\$schema": "https://opencode.ai/config.json",
 "provider": {"fake": {"npm": "@ai-sdk/openai-compatible", "name": "Fake",
   "options": {"baseURL": "http://127.0.0.1:$PORT/v1", "apiKey": "x"},
   "models": {"fake": {"name": "Fake"}}}},
 "model": "fake/fake", "small_model": "fake/fake",
 "permission": {"bash": "ask"}, "autoupdate": false, "share": "disabled"}
EOF
    for a in $AGENTS; do "$D/agentally" hooks install "$a"; done
    "$D/agentally" hooks status
    hooks_through_us "$D/agentally" "$D/agents.sh"
    printf 'model: '
    curl -s -X POST "http://127.0.0.1:$PORT/v1/chat/completions" \
        -d '{"messages":[{"role":"user","content":"hi"}]}' | cut -c1-80
    echo
}

case ${1:-} in
setup) setup ;;
start)
    n=$2; shift 2
    cd "$WORK" && tmux new -d -s "$n" -x 150 -y 40 "$*"
    sleep 12; screen "$n" 20 ;;
say)
    tmux send-keys -t "$2" -l "$3"; sleep 0.3; tmux send-keys -t "$2" Enter
    sleep "${4:-5}"; screen "$2" ;;
key) tmux send-keys -t "$2" "$3"; sleep "${4:-3}"; screen "$2" ;;
screen) screen "$2" 30 ;;
logs)
    echo "== states (agent state id, on each change)"
    cat "$D/states.log" 2>/dev/null
    echo "== hooks (event, detail, session)"
    python3 -I - "$D/hooks.log" <<'EOF'
import json, sys
try:
    lines = open(sys.argv[1]).readlines()
except OSError:
    lines = []
for line in lines:
    t, rest = line[:8], line[9:]
    i = rest.find("{")
    try:
        d = json.loads(rest[i:])
    except ValueError:
        d = {}
    print(t, rest[:i].strip(), d.get("hook_event_name") or d.get("hookEventName"),
          d.get("notification_type") or d.get("detail") or "",
          (d.get("session_id") or d.get("sessionId") or "")[:8])
EOF
    echo "== daemon"
    grep session "$D/daemon.out" | tail -n 12 ;;
clear) : >"$D/states.log"; : >"$D/hooks.log"; : >"$D/model.log" ;;
stop)
    stop_all
    hooks_through_us "$D/agents.sh" "$D/agentally"
    for a in $AGENTS; do "$D/agentally" hooks uninstall "$a"; done ;;
# Used by setup and by the hooks, not by hand:
watch)
    prev=
    while :; do
        now=$("$D/agentally" sessions 2>/dev/null | awk '{print $1, $3, $2}' | tr '\n' ';')
        [ "$now" != "$prev" ] && echo "$(date +%T.%N | cut -c1-12) $now" >>"$D/states.log"
        prev=$now
        sleep 0.15
    done ;;
hook)
    shift
    in=$(cat)
    printf '%s %s %s\n' "$(date +%T)" "$*" "$in" >>"$D/hooks.log"
    printf '%s' "$in" | "$D/agentally" hook "$@" ;;
*) sed -n '2,22p' "$0"; exit 2 ;;
esac
