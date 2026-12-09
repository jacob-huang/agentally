#!/usr/bin/env python3
"""Mic gating test: record the AU05 mic while logging key events (heartbeat on,
so keys type nothing), then print audio level per 250 ms with key presses marked.

    micgate.py [--seconds 15]
Audio goes to build/mic-gating.wav (git-ignored); key log to fixtures/.
"""
import argparse, array, json, math, os, subprocess, sys, time, wave
here = os.path.dirname(os.path.abspath(__file__)); root = os.path.dirname(here)
ap = argparse.ArgumentParser(); ap.add_argument("--seconds", type=int, default=15); a = ap.parse_args()
wav = os.path.join(root, "build", "mic-gating.wav"); os.makedirs(os.path.dirname(wav), exist_ok=True)
log = os.path.join(root, "fixtures", "2026-12-08-mic-gating.jsonl")
if os.path.exists(log): os.remove(log)
cap = subprocess.Popen([sys.executable, "-I", os.path.join(here, "au05cap.py"), "capture", "--heartbeat",
                        "--seconds", str(a.seconds + 1), "--label", "mic-gating", "--jsonl", log],
                       stdout=subprocess.DEVNULL)
t_cap = time.monotonic(); time.sleep(0.3)
t_rec = time.monotonic()
print(f"recording {a.seconds} s: speak continuously; hold the top key for ~4 s in the middle", flush=True)
subprocess.run(["arecord", "-q", "-D", "plughw:CARD=AU05", "-f", "S16_LE", "-r", "48000", "-c", "2",
                "-d", str(a.seconds), wav], check=True)
cap.wait()
offset = t_rec - t_cap  # key-log time minus this offset = audio time (approx, ±50 ms)
events = []
for line in open(log):
    r = json.loads(line)
    if r.get("desc", "").startswith("KEY"):
        events.append((r["t"] - offset, r["desc"]))
w = wave.open(wav); n = w.getnframes(); data = array.array("h", w.readframes(n))
step = 48000 // 4
print(f"{'t(s)':>6} {'rmsL':>6} {'rmsR':>6} {'zeros%':>6}  level")
for i in range(0, n, step):
    blk = data[2 * i:2 * (i + step)]
    L, R = blk[0::2], blk[1::2]
    rms = lambda x: math.sqrt(sum(v * v for v in x) / max(len(x), 1))
    zl = 100 * sum(1 for v in blk if v == 0) / max(len(blk), 1)
    t = i / 48000
    marks = " ".join(d.split(" action")[0] + (" DOWN" if d.endswith("1") else " UP") for et, d in events if t <= et < t + 0.25)
    lvl = rms(L)
    bar = "#" * min(50, int(20 * math.log10(lvl + 1)) if lvl > 0 else 0)
    print(f"{t:6.2f} {rms(L):6.0f} {rms(R):6.0f} {zl:6.1f}  {bar:<50} {marks}")
