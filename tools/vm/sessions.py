#!/usr/bin/env python3
"""Write a made-up sessions file for fakedaemon.py.

    sessions.py FILE SPEC...

SPEC: N:AGENT:STATE, then any of
    :orca            in an Orca terminal
    :pids=1,2        its processes, nearest first (bring-to-front picks the
                     window of the first one that has one)
    :cwd=/some/dir   its folder (default /home/tester/proj_N)
e.g. 1:claude:waiting:orca, or 2:codex:working:pids=4242,4200:cwd=/tmp/web-shop
"""
import json
import os
import sys

out = []
for spec in sys.argv[2:]:
    n, agent, state, *rest = spec.split(":")
    n = int(n)
    opts = dict(r.split("=", 1) if "=" in r else (r, "") for r in rest)
    out.append({
        "n": n, "mark": "", "agent": agent, "source": agent, "id": f"test-{n}",
        "state": state, "cwd": opts.get("cwd", f"/home/tester/proj_{n}"),
        "orca": f"term_{n}" if "orca" in opts else None,
        "pids": [int(p) for p in opts["pids"].split(",")] if opts.get("pids") else [],
        "updated_ms_ago": 0,
    })
with open(sys.argv[1] + ".tmp", "w") as f:
    json.dump(out, f)
os.replace(sys.argv[1] + ".tmp", sys.argv[1])
