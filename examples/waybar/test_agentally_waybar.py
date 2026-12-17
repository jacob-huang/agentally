"""Tests for agentally-waybar.py against a fake agentallyd on a temporary
socket. Run: python3 -m unittest discover -s examples/waybar"""

import importlib.util
import json
import os
import socket
import subprocess
import sys
import tempfile
import threading
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "agentally-waybar.py")
spec = importlib.util.spec_from_file_location("agentally_waybar", SCRIPT)
waybar = importlib.util.module_from_spec(spec)
spec.loader.exec_module(waybar)


def status(**kw):
    s = {
        "api": 1,
        "daemon": "0.3.16",
        "connected": True,
        "key_unit_online": True,
        "battery": {"millivolts": 4100, "percent": 80, "charging": True},
        "agent_state": "idle",
        "config_error": None,
    }
    s.update(kw)
    return s


def session(n, agent, state, cwd):
    return {"n": n, "mark": str(n), "agent": agent, "source": agent, "id": f"id-{n}",
            "state": state, "cwd": cwd, "updated_ms_ago": 0}


class Render(unittest.TestCase):
    def test_a_mark_per_session_in_id_order_with_state_colours(self):
        out = waybar.render(
            status(agent_state="waiting"),
            [session(2, "codex", "working", "/p/api"), session(1, "claude", "waiting", "/p/web")],
        )
        self.assertEqual(
            out["text"],
            "<span color='#f6a00a'>●1</span> <span color='#3584e4'>■2</span>",
        )
        self.assertEqual(out["class"], "waiting")
        self.assertEqual(
            out["tooltip"].split("\n"),
            [
                "Ulanzi Vibekey AU05: battery 80%, charging",
                "Agents: waiting for you",
                "●1  claude  web  waiting for you",
                "■2  codex  api  working",
            ],
        )

    def test_without_daemon_receiver_or_sessions(self):
        self.assertEqual(waybar.render(None, [])["class"], "offline")
        self.assertEqual(waybar.render(None, [])["tooltip"], "agentallyd is not running")
        away = waybar.render(status(connected=False), [session(1, "claude", "working", "/p")])
        self.assertEqual((away["class"], away["text"]), ("noreceiver", "<span color='#9a9996'>○</span>"))
        self.assertIn("Ulanzi Vibekey AU05: receiver not connected", away["tooltip"])
        none = waybar.render(status(), [])
        self.assertIn("No agent sessions", none["tooltip"])

    def test_header_names_the_active_device(self):
        remote = {"id": "siri_remote", "name": "Apple TV Siri Remote"}
        self.assertEqual(
            waybar.header(status(device=remote, battery={"percent": 87})),
            "Apple TV Siri Remote: battery 87%",
        )
        self.assertEqual(
            waybar.header(status(device=remote, battery=None)),
            "Apple TV Siri Remote: connected",
        )
        self.assertEqual(
            waybar.header(status(device=remote, connected=False)),
            "Apple TV Siri Remote: not connected",
        )
        self.assertEqual(
            waybar.header(status(device=remote, key_unit_online=False)),
            "Apple TV Siri Remote: off or asleep",
        )
        # An old daemon sends no device object: it drives the AU05.
        old = status()
        old.pop("device", None)
        self.assertTrue(waybar.header(old).startswith("Ulanzi Vibekey AU05: "))

    def test_markup_is_escaped_and_config_errors_show(self):
        out = waybar.render(
            status(config_error='bindings.key2.tap: unknown modifier "ctlr"'),
            [session(1, "gemini", "done", "/p/a<b&c")],
        )
        self.assertIn("◆1  gemini  a&lt;b&amp;c  done", out["tooltip"])
        self.assertIn('Config not applied: bindings.key2.tap: unknown modifier "ctlr"', out["tooltip"])


class FakeDaemon:
    """Answers status and sessions; on subscribe sends `subscribed`, then the
    lines in `self.events` as they are queued."""

    def __init__(self, path, api=1):
        self.path, self.api = path, api
        self.status, self.sessions = status(), []
        self.events = []
        self.cond = threading.Condition()
        self.closed = False
        self.srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.srv.bind(path)
        self.srv.listen()
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            try:
                conn, _ = self.srv.accept()
            except OSError:
                return
            threading.Thread(target=self.handle, args=(conn,), daemon=True).start()

    def handle(self, conn):
        with conn:
            line = conn.makefile("rb").readline()
            cmd = json.loads(line)["cmd"]
            if cmd == "status":
                conn.sendall(json.dumps({"type": "status", "status": self.status}).encode() + b"\n")
            elif cmd == "sessions":
                conn.sendall(json.dumps({"type": "sessions", "sessions": self.sessions}).encode() + b"\n")
            elif cmd == "subscribe":
                conn.sendall(json.dumps({"type": "subscribed", "api": self.api}).encode() + b"\n")
                sent = 0
                while True:
                    with self.cond:
                        self.cond.wait_for(lambda: sent < len(self.events) or self.closed)
                        if self.closed:
                            return
                        pending = self.events[sent:]
                        sent = len(self.events)
                    for e in pending:
                        conn.sendall(e.encode() + b"\n")

    def send(self, line):
        with self.cond:
            self.events.append(line)
            self.cond.notify_all()

    def close(self):
        with self.cond:
            self.closed = True
            self.cond.notify_all()
        self.srv.close()


class Follow(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.path = os.path.join(self.dir.name, "agentallyd.sock")

    def tearDown(self):
        self.dir.cleanup()

    def start(self):
        env = dict(os.environ, AGENTALLY_SOCKET=self.path)
        self.proc = subprocess.Popen([sys.executable, "-I", SCRIPT], env=env,
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.addCleanup(self.proc.kill)
        self.addCleanup(self.proc.stdout.close)
        self.addCleanup(self.proc.stderr.close)

    def line(self):
        result = []
        t = threading.Thread(target=lambda: result.append(self.proc.stdout.readline()))
        t.start()
        t.join(10)
        self.assertTrue(result and result[0], "no output within 10 s")
        return json.loads(result[0])

    def test_follows_events_skips_unknown_kinds_and_reconnects(self):
        daemon = FakeDaemon(self.path)
        self.start()
        # The first line comes on subscribing: idle, no sessions.
        self.assertEqual(self.line()["class"], "idle")

        # An event kind from a future agentallyd, then an unparsable line:
        # both skipped. Then the state changes.
        daemon.send('{"type":"event","t_ms":2,"event":{"kind":"something_new","x":1}}')
        daemon.send("not json")
        daemon.status = status(agent_state="waiting")
        daemon.sessions = [session(1, "claude", "waiting", "/p/web")]
        daemon.send('{"type":"event","t_ms":3,"event":{"kind":"agent","state":"waiting"}}')
        out = self.line()
        self.assertEqual((out["class"], out["text"]), ("waiting", "<span color='#f6a00a'>●1</span>"))

        # The daemon goes away: shown as offline.
        daemon.close()
        os.unlink(self.path)
        self.assertEqual(self.line()["class"], "offline")

    def test_warns_once_about_a_newer_api(self):
        daemon = FakeDaemon(self.path, api=2)
        self.start()
        self.assertEqual(self.line()["class"], "idle")
        daemon.close()
        self.proc.kill()
        self.assertIn("written for API 1, agentallyd has 2", self.proc.stderr.read())


if __name__ == "__main__":
    unittest.main()
