#!/usr/bin/env python3
"""A stand-in for agentallyd's socket, for tray tests in a machine without a
keypad: always "connected", sessions from a JSON file (rewrite it to change
them; subscribers get a "sessions" event), and every request logged.
With FAKE_DEVICES=1 two devices are set up (the AU05 and the Siri Remote),
for the menus' Device submenu; `device.use` switches between them.

    fakedaemon.py SOCKET SESSIONS.json LOG
"""
import json, os, socket, sys, threading, time

sock_path, sessions_path, log_path = sys.argv[1:4]
subscribers = []
lock = threading.Lock()
two_devices = os.environ.get("FAKE_DEVICES") == "1"
NAMES = {"au05": ("Ulanzi AU05", "Keypad"), "siri_remote": ("Siri Remote", "Siri Remote")}
active = {"id": "au05", "automatic": True}


def log(line):
    with open(log_path, "a") as f:
        f.write(f"{time.strftime('%H:%M:%S')} {line}\n")


def sessions():
    try:
        with open(sessions_path) as f:
            return json.load(f)
    except (OSError, ValueError):
        return []


def status():
    s = sessions()
    order = ["listening", "waiting", "error", "working", "done", "idle"]
    urgent = min((x["state"] for x in s), key=order.index, default="idle")
    st = {
        "daemon": "fake", "connected": True, "serial": None, "conflict": None,
        "receiver_firmware": "4.6.3", "key_unit_firmware": "4.6.3", "key_unit_online": True,
        "mode": None, "battery": {"millivolts": 4000, "percent": 80, "charging": False},
        "heartbeats_sent": 0, "last_echo_ms_ago": None, "last_input_ms_ago": None,
        "subscribers": len(subscribers), "agent_state": urgent, "sessions": len(s),
        "lights": None, "lighting_mode": None, "config_path": None, "config_error": None,
        "injection_error": None, "voice_error": None, "voice_deliver": "type",
        "voice_deliver_switched": False, "focus_app": None, "profile": None,
        "key_table": [], "key_table_age_ms": None, "input_grabbed": False,
        "input_grab_error": None, "update": None,
    }
    if two_devices:
        name, short = NAMES[active["id"]]
        st["device"] = {
            "id": active["id"], "name": name, "short": short, "controls": [],
            "lights": active["id"] == "au05", "battery": True,
            "settings": active["id"] == "au05", "automatic": active["automatic"],
        }
        st["devices"] = [
            {"id": i, "name": n, "set_up": True, "present": True, "active": i == active["id"]}
            for i, (n, _) in NAMES.items()
        ]
    return st


def send(conn, msg):
    conn.sendall((json.dumps(msg) + "\n").encode())


def serve(conn):
    f = conn.makefile()
    for line in f:
        req = json.loads(line)
        cmd = req.get("cmd")
        log(f"request {json.dumps(req)}")
        if cmd == "status":
            send(conn, {"type": "status", "status": status()})
        elif cmd == "sessions":
            send(conn, {"type": "sessions", "sessions": sessions()})
        elif cmd == "subscribe":
            send(conn, {"type": "subscribed"})
            with lock:
                subscribers.append(conn)
            return  # kept open; events are pushed
        elif cmd == "device.use" and two_devices:
            dev = req.get("device")
            if dev == "auto":
                active.update(id="au05", automatic=True)
            elif dev in NAMES:
                active.update(id=dev, automatic=False)
            else:
                send(conn, {"type": "error", "message": f"unknown device {dev!r}"})
                continue
            send(conn, {"type": "ok"})
            push({"kind": "active_device", "device": active["id"]})
        else:
            send(conn, {"type": "ok"})
    conn.close()


def push(event):
    msg = {"type": "event", "t_ms": int(time.time() * 1000), "event": event}
    with lock:
        for c in list(subscribers):
            try:
                send(c, msg)
            except OSError:
                subscribers.remove(c)


def watch():
    last = None
    press = sessions_path + ".press"
    while True:
        # `touch SESSIONS.press`: one tap of the top key, as the keypad sends it.
        if os.path.exists(press):
            os.unlink(press)
            push({"kind": "button", "button": "key1", "pressed": True})
            push({"kind": "button", "button": "key1", "pressed": False})
        try:
            m = os.stat(sessions_path).st_mtime_ns
        except OSError:
            m = None
        if m != last:
            last = m
            push({"kind": "sessions", "count": len(sessions())})
        time.sleep(0.3)


if os.path.exists(sock_path):
    os.unlink(sock_path)
srv = socket.socket(socket.AF_UNIX)
srv.bind(sock_path)
srv.listen()
threading.Thread(target=watch, daemon=True).start()
log("listening")
while True:
    c, _ = srv.accept()
    threading.Thread(target=serve, args=(c,), daemon=True).start()
