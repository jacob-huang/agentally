#!/usr/bin/env python3
"""Waybar module for agentally: a mark per agent session, in the colour of its
state, with the keypad and the sessions in the tooltip. An example of the
socket API (docs/API.md); standard library only.

Waybar config (~/.config/waybar/config.jsonc):

    "custom/agentally": {
        "exec": "~/.local/bin/agentally-waybar.py",
        "return-type": "json",
        "restart-interval": 5
    }

It prints one JSON line whenever what it shows changes: `text` (Pango
markup), `tooltip`, `class` (the most urgent state, or `offline` /
`noreceiver`) and `alt` (the same), for CSS such as

    #custom-agentally.waiting { background: #3d2c00; }
"""

import json
import os
import socket
import sys
import tempfile
import time
from html import escape

# The API version this was written for (docs/API.md). A daemon with a higher
# one changed something incompatibly; it still tries, and says so once.
API = 1
# Read status again this often without events (a daemon that went away
# without closing the socket).
REFRESH_S = 30
RECONNECT_S = 5

# As the GNOME extension and the menu bar: most urgent first.
ORDER = ["listening", "waiting", "error", "working", "done", "idle"]
WORDS = {
    "listening": "listening",
    "waiting": "waiting for you",
    "error": "error",
    "working": "working",
    "done": "done",
    "idle": "idle",
}
COLORS = {
    "listening": "#c061cb",
    "waiting": "#f6a00a",
    "error": "#e01b24",
    "working": "#3584e4",
    "done": "#33d17a",
    "idle": "#9a9996",
    "offline": "#5e5c64",
    "noreceiver": "#9a9996",
}
SHAPES = {"claude": "●", "codex": "■", "pi": "▲"}
OTHER = "◆"
# Events after which status or sessions may have changed; others are skipped,
# and so are event kinds this script does not know.
REFRESH_ON = {"agent", "sessions", "device", "battery", "config"}


def socket_path():
    """Where agentallyd listens (docs/API.md)."""
    if os.environ.get("AGENTALLY_SOCKET"):
        return os.environ["AGENTALLY_SOCKET"]
    run = os.environ.get("XDG_RUNTIME_DIR")
    if run:
        return os.path.join(run, "agentally", "agentallyd.sock")
    user = os.environ.get("USER", "user")
    return os.path.join(tempfile.gettempdir(), f"agentally-{user}", "agentallyd.sock")


def request(cmd):
    """One request, one reply."""
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.settimeout(5)
        s.connect(socket_path())
        s.sendall(json.dumps({"cmd": cmd}).encode() + b"\n")
        line = s.makefile("rb").readline()
    if not line:
        raise ConnectionError("agentallyd closed the connection")
    return json.loads(line)


def snapshot():
    """(status, sessions), or (None, []) if agentallyd does not answer."""
    try:
        status = request("status").get("status")
        sessions = request("sessions").get("sessions", [])
    except (OSError, ValueError):
        return None, []
    return status, sessions


def header(status):
    """The device line; an older daemon names no device and drives the AU05."""
    device = status.get("device") or {}
    name = device.get("name") or "Ulanzi Vibekey AU05"
    au05 = not device or device.get("id") == "au05"
    if not status.get("connected"):
        if status.get("conflict"):
            return f"{name}: {status['conflict']}"
        return f"{name}: receiver not connected" if au05 else f"{name}: not connected"
    if status.get("key_unit_online") is False:
        return f"{name}: off or asleep"
    battery = status.get("battery") or {}
    if battery.get("percent") is None:
        return f"{name}: connected"
    charging = ", charging" if battery.get("charging") else ""
    return f"{name}: battery {battery['percent']}%{charging}"


def mark(session):
    """The session's one-character ID (older daemons send only `n`)."""
    if session.get("mark"):
        return session["mark"]
    n = session.get("n") or 0
    chars = "123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
    return "" if n == 0 else (chars[n - 1] if n <= len(chars) else "*")


def render(status, sessions):
    """The Waybar JSON object for one snapshot."""
    if status is None:
        state, tip = "offline", "agentallyd is not running"
        return {"text": span("○", state), "tooltip": tip, "class": state, "alt": state}
    order = sorted(sessions, key=lambda s: (not s.get("n"), s.get("n") or 0, s.get("id", "")))
    if not status.get("connected"):
        state = "noreceiver"
    else:
        state = status.get("agent_state") or "idle"
    if state == "noreceiver" or not order:
        text = span("○" if state == "noreceiver" else "●", state)
    else:
        text = " ".join(
            span(f"{SHAPES.get(agent(s), OTHER)}{mark(s)}", s.get("state", "idle"))
            for s in order
        )
    lines = [header(status)]
    if order:
        lines.append(f"Agents: {WORDS.get(status.get('agent_state'), 'idle')}")
    else:
        lines.append("No agent sessions")
    if status.get("config_error"):
        lines.append(f"Config not applied: {status['config_error']}")
    for s in order:
        place = os.path.basename((s.get("cwd") or "").rstrip("/")) or s.get("id", "")[:8]
        lines.append(
            f"{SHAPES.get(agent(s), OTHER)}{mark(s)}  {agent(s)}  {place}  "
            f"{WORDS.get(s.get('state'), s.get('state'))}"
        )
    return {
        "text": text,
        "tooltip": escape("\n".join(lines), quote=False),
        "class": state,
        "alt": state,
    }


def agent(session):
    return session.get("agent") or session.get("source", "")


def span(text, state):
    return f"<span color='{COLORS.get(state, COLORS['idle'])}'>{escape(text, quote=False)}</span>"


def emit(obj, last):
    """Print `obj` if it differs from the last line printed."""
    line = json.dumps(obj, ensure_ascii=False)
    if line != last:
        print(line, flush=True)
    return line


def follow(last):
    """One subscription, until agentallyd goes away. Returns the last line
    printed."""
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.connect(socket_path())
        s.settimeout(REFRESH_S)
        s.sendall(b'{"cmd":"subscribe"}\n')
        reader = s.makefile("rb")
        warned = False
        while True:
            try:
                raw = reader.readline()
            except (socket.timeout, TimeoutError):
                last = emit(render(*snapshot()), last)
                continue
            if not raw:
                return last
            try:
                msg = json.loads(raw)
            except ValueError:
                continue
            # Subscribed: show the current state, then follow the events.
            if msg.get("type") == "subscribed":
                if msg.get("api", 0) > API and not warned:
                    print(f"agentally-waybar: written for API {API}, agentallyd has {msg['api']}",
                          file=sys.stderr)
                    warned = True
            elif msg.get("type") != "event" or msg.get("event", {}).get("kind") not in REFRESH_ON:
                continue
            last = emit(render(*snapshot()), last)


def main():
    last = None
    while True:
        try:
            last = follow(last)
        except OSError:
            pass
        last = emit(render(None, []), last)
        time.sleep(RECONNECT_S)


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
