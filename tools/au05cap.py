#!/usr/bin/env python3
"""AU05 Phase 0 capture tool (stdlib only, Linux hidraw).

Holds the standard input interface (2) and the vendor channel (3) open, logs
every raw interface-2 report and every decrypted interface-3 frame with a
timestamp, and optionally sends the Studio heartbeat so the device switches
to vendor key events.

    au05cap.py selftest
    au05cap.py capture [--heartbeat] [--online] [--seconds N] [--jsonl FILE] [--label TEXT]
    au05cap.py query HEX...           # send one plaintext frame, print replies for 1 s

Read-only by design: `query` refuses anything whose access byte is not GET
(0x01) unless --allow-write is given.
"""
import argparse, glob, json, os, select, struct, sys, time

VID, PID = 0xFFF1, 0x00DD
# TEA key from Ulanzi's host software (protocol constant, same for every unit).
KEY = bytes.fromhex("cabaa5ca6d8a2abcba9e5acaca8bb89b")
K = struct.unpack("<4I", KEY)
DELTA, M = 0x9E3779B9, 0xFFFFFFFF


def tea_enc(block):
    v0, v1 = struct.unpack("<2I", block); s = 0
    for _ in range(32):
        s = (s + DELTA) & M
        v0 = (v0 + ((((v1 << 4) + K[0]) & M) ^ ((v1 + s) & M) ^ (((v1 >> 5) + K[1]) & M))) & M
        v1 = (v1 + ((((v0 << 4) + K[2]) & M) ^ ((v0 + s) & M) ^ (((v0 >> 5) + K[3]) & M))) & M
    return struct.pack("<2I", v0, v1)


def tea_dec(block):
    v0, v1 = struct.unpack("<2I", block); s = (DELTA * 32) & M
    for _ in range(32):
        v1 = (v1 - ((((v0 << 4) + K[2]) & M) ^ ((v0 + s) & M) ^ (((v0 >> 5) + K[3]) & M))) & M
        v0 = (v0 - ((((v1 << 4) + K[0]) & M) ^ ((v1 + s) & M) ^ (((v1 >> 5) + K[1]) & M))) & M
        s = (s - DELTA) & M
    return struct.pack("<2I", v0, v1)


def build_report(plain):
    """64-byte plaintext -> 64-byte output report (0x55 + first 63 cipher bytes)."""
    p = bytes(plain).ljust(64, b"\0")[:64]
    ct = b"".join(tea_enc(p[i:i + 8]) for i in range(0, 64, 8))
    return b"\x55" + ct[:63]


def parse_report(rep):
    """Input report (with or without 0x55) -> 56 decrypted bytes."""
    d = rep[1:] if rep and rep[0] == 0x55 else rep
    return b"".join(tea_dec(d[i:i + 8]) for i in range(0, 56, 8))


def selftest():
    vectors = [  # from vibekey-lite docs/protocol.md
        ("0000000000000000", "3890c499a360aaad"),
        ("0106500100000000", "57df12e602d79dfd"),
        ("010b880100000000", "4e3e821620cff3ac"),
        ("010b890401000000", "2ffe1aad13005a55"),
    ]
    ok = True
    for p, c in vectors:
        got = tea_enc(bytes.fromhex(p)).hex()
        back = tea_dec(bytes.fromhex(c)).hex()
        good = got == c and back == p
        ok &= good
        print(f"{'ok ' if good else 'BAD'} {p} -> {got}")
    hb = bytes.fromhex("0601230001")
    assert parse_report(build_report(hb))[:5] == hb
    print("round trip ok"); return 0 if ok else 1


def find_nodes():
    nodes = {}
    for path in glob.glob("/sys/class/hidraw/hidraw*"):
        try:
            ue = open(f"{path}/device/uevent").read()
        except OSError:
            continue
        if f"HID_ID=0003:0000{VID:04X}:0000{PID:04X}" not in ue:
            continue
        iface = os.path.basename(os.path.realpath(f"{path}/device/..")).rsplit(".", 1)[-1]
        nodes[int(iface)] = "/dev/" + os.path.basename(path)
    if 3 not in nodes:
        sys.exit(f"AU05 vendor channel not found (nodes: {nodes})")
    return nodes


def describe(pt):
    cmd, flags = pt[0] & 0x1F, pt[0] >> 5
    if cmd == 0x0B and pt[1] == 0x10:
        return f"KEY index={pt[4]} action=0x{pt[2]:02x} state={pt[3]}"
    if cmd == 0x0B and pt[1] == 0x7B:
        return f"BATTERY-NOTICE mV={pt[2] | pt[3] << 8} pct={pt[5]} b6=0x{pt[6]:02x} b7=0x{pt[7]:02x}"
    if cmd == 0x0B:
        return f"NOTICE sub=0x{pt[1]:02x}"
    if pt[:5] == bytes.fromhex("0601230001"):
        return "HEARTBEAT-ECHO"
    return f"cmd=0x{cmd:02x} flags={flags} grp=0x{pt[1]:02x} op=0x{pt[2]:02x} acc=0x{pt[3]:02x}"


def trim(b):
    return b.rstrip(b"\0").hex(" ") or "00"


def capture(a):
    nodes = find_nodes()
    fds = {i: os.open(p, os.O_RDWR | os.O_NONBLOCK) for i, p in nodes.items()}
    print(f"# nodes {nodes}  heartbeat={a.heartbeat} online={a.online} label={a.label!r}", flush=True)
    out = open(a.jsonl, "a") if a.jsonl else None
    t0 = time.monotonic(); next_hb = t0
    hb = build_report(bytes.fromhex("0601230001"))

    def log(kind, **kw):
        ts = time.monotonic() - t0
        rec = {"t": round(ts, 4), "kind": kind, "label": a.label, **kw}
        if out:
            out.write(json.dumps(rec) + "\n"); out.flush()
        return ts

    if a.online:
        os.write(fds[3], build_report(bytes.fromhex("0101100003")))
        log("tx", plain="01 01 10 00 03")
    try:
        while a.seconds == 0 or time.monotonic() - t0 < a.seconds:
            now = time.monotonic()
            if a.heartbeat and now >= next_hb:
                os.write(fds[3], hb); next_hb = now + 0.8
            r, _, _ = select.select(list(fds.values()), [], [], 0.05)
            for iface, fd in fds.items():
                if fd not in r:
                    continue
                try:
                    data = os.read(fd, 64)
                except BlockingIOError:
                    continue
                except OSError as e:
                    print(f"# read error on if{iface}: {e}; device gone?"); return 1
                if iface == 3:
                    pt = parse_report(data)
                    d = describe(pt)
                    ts = log("if3", raw=data.hex(), plain=pt.hex(), desc=d)
                    if d == "HEARTBEAT-ECHO" and not a.verbose:
                        continue
                    print(f"{ts:9.3f} if3 {d:<40} {trim(pt)}", flush=True)
                else:
                    ts = log(f"if{iface}", raw=data.hex())
                    note = ""
                    if data[0] == 3 and len(data) > 3:
                        keys = [k for k in data[3:9] if k]
                        note = f"KBD mod=0x{data[1]:02x} keys={[hex(k) for k in keys]}" + ("  <- 0x01 voice/ErrorRollOver" if 1 in keys else "")
                    elif data[0] == 2:
                        note = f"MOUSE btn=0x{data[1]:02x} wheel={struct.unpack('b', data[4:5])[0]}"
                    elif data[0] == 1:
                        note = f"CONSUMER 0x{data[1] | data[2] << 8:04x}"
                    print(f"{ts:9.3f} if{iface} {note:<40} {data.hex(' ')}", flush=True)
    except KeyboardInterrupt:
        pass
    finally:
        if a.online:
            os.write(fds[3], build_report(bytes.fromhex("0101100000")))
            log("tx", plain="01 01 10 00 00")
        for fd in fds.values():
            os.close(fd)
    return 0


def query(a):
    plain = bytes.fromhex("".join(a.hex))
    if len(plain) > 3 and plain[3] != 0x01 and plain[0] != 0x06 and not a.allow_write:
        sys.exit("refusing non-GET frame without --allow-write")
    fd = os.open(find_nodes()[3], os.O_RDWR | os.O_NONBLOCK)
    os.write(fd, build_report(plain))
    end = time.monotonic() + a.wait
    while time.monotonic() < end:
        r, _, _ = select.select([fd], [], [], 0.05)
        if r:
            pt = parse_report(os.read(fd, 64))
            print(f"{describe(pt):<40} {trim(pt)}")
    os.close(fd)


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("selftest")
    c = sub.add_parser("capture")
    c.add_argument("--heartbeat", action="store_true", help="send 06 01 23 00 01 every 0.8 s")
    c.add_argument("--online", action="store_true", help="send host-online 01 01 10 00 03 at start, 00 at exit")
    c.add_argument("--seconds", type=float, default=30)
    c.add_argument("--jsonl")
    c.add_argument("--label", default="")
    c.add_argument("-v", "--verbose", action="store_true", help="also print heartbeat echoes")
    q = sub.add_parser("query")
    q.add_argument("hex", nargs="+")
    q.add_argument("--wait", type=float, default=1.0)
    q.add_argument("--allow-write", action="store_true")
    a = ap.parse_args()
    return {"selftest": lambda: selftest(), "capture": lambda: capture(a), "query": lambda: query(a)}[a.cmd]()


if __name__ == "__main__":
    sys.exit(main() or 0)
