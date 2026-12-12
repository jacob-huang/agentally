#!/bin/sh
# Drive Ulanzi Studio through each AI agent state on macOS while capturing the
# AU05 vendor channel. Studio's AI hooks must be enabled. Each state is spoken
# aloud with `say` so whoever watches the lights knows which one is active.
#   studio_states.sh [seconds-per-state] [all|contrast]
# "contrast" alternates idle and notification, the only two states Studio
# renders differently on the AU05.
set -u
cd "$(dirname "$0")"
DWELL=${1:-10}
SEQ=${2:-all}
HOOK="$HOME/Library/Application Support/Ulanzi/UlanziDeck/ustudio-cli/bin/1.0.24/ustudio-cli-hook"
[ -x "$HOOK" ] || { echo "hook binary not found: $HOOK"; exit 1; }
STAMP=$(date +%Y%m%d-%H%M%S)
OUT="states-$STAMP.jsonl"; MARKS="marks-$STAMP.jsonl"
TOTAL=$(( DWELL * 10 + 10 ))
python3 -I au05cap_mac.py capture --seconds "$TOTAL" --poll-lighting 0.5 --label studio-states --jsonl "$OUT" > "capture-$STAMP.log" 2>&1 &
CAP=$!
sleep 3
fire() { # agent event spoken-name
  python3 -c 'import json,sys,time; print(json.dumps({"wall": round(time.time(),4), "agent": sys.argv[1], "event": sys.argv[2], "state": sys.argv[3]}))' "$1" "$2" "$3" >> "$MARKS"
  say "$3" &
  printf '{"hook_event_name":"%s","session_id":"agentally-capture","cwd":"%s"}' "$2" "$PWD" \
    | "$HOOK" --agent "$1" --event "$2" > /dev/null 2>> "hook-$STAMP.err"
  echo "$(date +%T) $1 $2 -> $3"
  sleep "$DWELL"
}
say "baseline"; sleep 4
if [ "$SEQ" = contrast ]; then
  for i in 1 2; do
    fire claude-code SessionStart      idle
    fire claude-code PermissionRequest notification
  done
  fire claude-code SessionStart idle
  say "done"; kill $CAP 2>/dev/null; wait $CAP
  echo "capture: $OUT  marks: $MARKS"; exit 0
fi
fire claude-code SessionStart       idle
fire claude-code UserPromptSubmit   thinking
fire claude-code PreToolUse         working
fire claude-code PostToolUseFailure error
fire claude-code PreToolUse         working
fire claude-code Stop               attention
fire claude-code PermissionRequest  notification
fire claude-code PreCompact         sweeping
fire gemini-cli  SessionEnd         sleeping
fire claude-code SessionStart       idle
say "done"
wait $CAP
echo "capture: $OUT  marks: $MARKS  log: capture-$STAMP.log"
