#!/usr/bin/env python3
"""A fake model server for driving real coding agents in tests (see
agents.sh and README.md here): no account, no network, the same answer
every time.

Speaks OpenAI chat completions (/v1/chat/completions) and the Gemini API
(/v1beta/models/M:streamGenerateContent, :generateContent, :countTokens).
The last user message decides the reply:

    zzshell   a shell tool call (touch made-by-test.txt), then "Ran it."
              once the result comes back
    zzslow    wait 15 s first (time to press Escape mid-turn)
    zzfail    an error (OpenAI only)
    anything  "Done."

The triggers are made-up words because agents add their own text (system
reminders and the like) to the user's message. Logs one line per request.

    fakemodel.py PORT LOG
"""
import json
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT, LOG = int(sys.argv[1]), sys.argv[2]
SHELLS = ["run_shell_command", "bash", "shell", "Bash"]


def log(line):
    with open(LOG, "a") as f:
        f.write(time.strftime("%H:%M:%S ") + line + "\n")


def text_of(content):
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return " ".join(p.get("text", "") for p in content if isinstance(p, dict))
    return ""


def plan(last_role, last_text, tools):
    """("tool", name) or ("text", words), and how long to wait."""
    delay = 15 if "zzslow" in last_text else 0.3
    if last_role == "tool":
        return ("text", "Ran it."), 0.3
    if "zzshell" in last_text:
        for name in SHELLS:
            if name in tools:
                return ("tool", name), delay
    return ("text", "Done."), delay


class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def body(self):
        n = int(self.headers.get("content-length") or 0)
        raw = self.rfile.read(n) if n else b"{}"
        try:
            return json.loads(raw or b"{}")
        except ValueError:
            return {}

    def send_json(self, obj, code=200):
        data = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def start_sse(self):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("cache-control", "no-cache")
        self.send_header("connection", "close")
        self.end_headers()
        self.close_connection = True

    def sse(self, obj):
        self.wfile.write(b"data: " + (obj if isinstance(obj, bytes) else json.dumps(obj).encode()) + b"\n\n")
        self.wfile.flush()

    def do_GET(self):
        log(f"GET {self.path}")
        if "models" in self.path:
            self.send_json({"object": "list", "data": [{"id": "fake", "object": "model"}],
                            "models": [{"name": "models/gemini-2.5-pro"}]})
        else:
            self.send_json({}, 404)

    def do_POST(self):
        b = self.body()
        if self.path.startswith("/v1/chat/completions"):
            return self.openai(b)
        if ":countTokens" in self.path:
            log(f"POST {self.path}")
            return self.send_json({"totalTokens": 10})
        if ":streamGenerateContent" in self.path or ":generateContent" in self.path:
            return self.gemini(b)
        log(f"POST {self.path} (unknown)")
        self.send_json({"error": "unknown"}, 404)

    def openai(self, b):
        msgs = b.get("messages") or []
        last = msgs[-1] if msgs else {}
        if "zzfail" in text_of(last.get("content")):
            log("openai -> 400")
            return self.send_json({"error": {"message": "fake failure", "type": "invalid_request_error"}}, 400)
        tools = [t.get("function", {}).get("name") for t in b.get("tools") or []]
        (kind, what), delay = plan(last.get("role"), text_of(last.get("content")), tools)
        log(f"openai stream={b.get('stream')} last={last.get('role')}:{text_of(last.get('content'))[:40]!r} tools={len(tools)} -> {kind} {what}")
        time.sleep(delay)
        if kind == "tool":
            args = {"command": "touch made-by-test.txt", "description": "Make a file"}
            if what == "run_shell_command":
                args["is_background"] = False
            call = {"index": 0, "id": f"call_{time.time_ns()}", "type": "function",
                    "function": {"name": what, "arguments": json.dumps(args)}}
        usage = {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
        if not b.get("stream"):
            msg = {"role": "assistant", "content": what if kind == "text" else None}
            if kind == "tool":
                msg["tool_calls"] = [{k: v for k, v in call.items() if k != "index"}]
            return self.send_json({"id": "c1", "object": "chat.completion", "created": int(time.time()),
                                   "model": b.get("model", "fake"), "usage": usage,
                                   "choices": [{"index": 0, "message": msg,
                                                "finish_reason": "tool_calls" if kind == "tool" else "stop"}]})
        self.start_sse()
        head = {"id": "c1", "object": "chat.completion.chunk", "created": int(time.time()), "model": b.get("model", "fake")}
        delta = {"role": "assistant"}
        if kind == "tool":
            delta["tool_calls"] = [call]
        else:
            delta["content"] = what
        self.sse({**head, "choices": [{"index": 0, "delta": delta, "finish_reason": None}]})
        self.sse({**head, "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls" if kind == "tool" else "stop"}], "usage": usage})
        self.sse(b"[DONE]")

    def gemini(self, b):
        contents = b.get("contents") or []
        last = contents[-1] if contents else {}
        parts = last.get("parts") or []
        role = "tool" if any("functionResponse" in p for p in parts) else last.get("role")
        tools = [d.get("name") for t in b.get("tools") or [] for d in t.get("functionDeclarations") or []]
        gc = b.get("generationConfig") or {}
        wants_json = gc.get("responseMimeType") == "application/json"
        (kind, what), delay = plan(role, text_of(parts), tools)
        if wants_json:
            kind, what, delay = "text", json.dumps({"reasoning": "fake", "next_speaker": "user", "model_choice": "flash", "complexity_score": 1}), 0
        log(f"gemini {self.path.split('/')[-1][:60]} last={role}:{text_of(parts)[:40]!r} tools={len(tools)} json={wants_json} -> {kind} {what[:40]}")
        time.sleep(delay)
        part = {"functionCall": {"name": what, "args": {"command": "touch made-by-test.txt", "description": "Make a file"}}} if kind == "tool" else {"text": what}
        resp = {"candidates": [{"index": 0, "content": {"role": "model", "parts": [part]}, "finishReason": "STOP"}],
                "usageMetadata": {"promptTokenCount": 10, "candidatesTokenCount": 5, "totalTokenCount": 15},
                "modelVersion": "fake"}
        if ":generateContent" in self.path:
            return self.send_json(resp)
        self.start_sse()
        self.sse(resp)


ThreadingHTTPServer(("127.0.0.1", PORT), H).serve_forever()
