#!/usr/bin/env python3
"""Write a made-up sessions file for fakedaemon.py.

    sessions.py FILE SPEC...   SPEC: N:AGENT:STATE[:orca], e.g. 1:claude:waiting:orca
"""
import json, sys

out = []
for spec in sys.argv[2:]:
    n, agent, state, *rest = spec.split(":")
    n = int(n)
    out.append({
        "n": n, "mark": "", "agent": agent, "source": agent, "id": f"test-{n}",
        "state": state, "cwd": f"/home/tester/proj_{n}",
        "orca": f"term_{n}" if "orca" in rest else None,
        "pids": [], "updated_ms_ago": 0,
    })
with open(sys.argv[1] + ".tmp", "w") as f:
    json.dump(out, f)
import os
os.replace(sys.argv[1] + ".tmp", sys.argv[1])
