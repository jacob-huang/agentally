#!/usr/bin/env python3
"""AU05 capture tool for macOS (stdlib + IOKit via ctypes, Python 3.9+).

Opens the AU05 HID interfaces non-exclusively, so it can run beside Ulanzi
Studio, and logs every input report (vendor channel decrypted) as JSON lines in
the same format as tools/au05cap.py, plus a wall-clock "wall" field for
aligning with other logs.

    au05cap_mac.py capture [--seconds N] [--poll-lighting SECS] [--jsonl FILE] [--label TEXT]
    au05cap_mac.py query HEX...     # send one GET frame, print replies for 1 s

Only output reports it sends: GET requests (`--poll-lighting` sends
`01 0b 88 01`; `query` refuses anything but GET). Output reports sent by
Studio are not visible on macOS; replies and acknowledgements are.
"""
import argparse, ctypes, ctypes.util, importlib.util, json, os, sys, time

# Codec shared with the Linux tool (loaded by path: python3 -I drops the script dir).
_spec = importlib.util.spec_from_file_location(
    "au05cap", os.path.join(os.path.dirname(os.path.abspath(__file__)), "au05cap.py"))
au05 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(au05)

VID, PID = 0xFFF1, 0x00DD
VENDOR_PAGE = 0xFFFC

iok = ctypes.cdll.LoadLibrary(ctypes.util.find_library("IOKit"))
cf = ctypes.cdll.LoadLibrary(ctypes.util.find_library("CoreFoundation"))
VP, U32, LONG = ctypes.c_void_p, ctypes.c_uint32, ctypes.c_long

def sig(lib, name, res, *args):
    f = getattr(lib, name); f.restype = res; f.argtypes = list(args); return f

sig(cf, "CFStringCreateWithCString", VP, VP, ctypes.c_char_p, U32)
sig(cf, "CFNumberCreate", VP, VP, ctypes.c_int, VP)
sig(cf, "CFNumberGetValue", ctypes.c_bool, VP, ctypes.c_int, VP)
sig(cf, "CFGetTypeID", LONG, VP)
sig(cf, "CFNumberGetTypeID", LONG)
sig(cf, "CFDictionarySetValue", None, VP, VP, VP)
sig(cf, "CFRunLoopGetCurrent", VP)
sig(cf, "CFRunLoopRunInMode", ctypes.c_int32, VP, ctypes.c_double, ctypes.c_bool)
sig(iok, "IOServiceMatching", VP, ctypes.c_char_p)
sig(iok, "IOServiceGetMatchingServices", ctypes.c_int, U32, VP, ctypes.POINTER(U32))
sig(iok, "IOIteratorNext", U32, U32)
sig(iok, "IOObjectRelease", ctypes.c_int, U32)
sig(iok, "IOHIDDeviceCreate", VP, VP, U32)
sig(iok, "IOHIDDeviceOpen", ctypes.c_int, VP, U32)
sig(iok, "IOHIDDeviceClose", ctypes.c_int, VP, U32)
sig(iok, "IOHIDDeviceGetProperty", VP, VP, VP)
sig(iok, "IOHIDDeviceScheduleWithRunLoop", None, VP, VP, VP)
sig(iok, "IOHIDDeviceRegisterInputReportCallback", None, VP, ctypes.POINTER(ctypes.c_uint8), LONG, VP, VP)
sig(iok, "IOHIDDeviceSetReport", ctypes.c_int, VP, U32, LONG, ctypes.POINTER(ctypes.c_uint8), LONG)

kCFRunLoopDefaultMode = VP.in_dll(cf, "kCFRunLoopDefaultMode")
kCFNumberIntType, kUTF8, kOutput = 9, 0x08000100, 1
ReportCB = ctypes.CFUNCTYPE(None, VP, ctypes.c_int, VP, U32, U32, ctypes.POINTER(ctypes.c_uint8), LONG)


def cfstr(s):
    return cf.CFStringCreateWithCString(None, s.encode(), kUTF8)


def cfnum(v):
    b = ctypes.c_int(v)
    return cf.CFNumberCreate(None, kCFNumberIntType, ctypes.byref(b))


def prop_int(dev, key):
    p = iok.IOHIDDeviceGetProperty(dev, cfstr(key))
    if not p or cf.CFGetTypeID(p) != cf.CFNumberGetTypeID():
        return None
    out = ctypes.c_int(0)
    cf.CFNumberGetValue(p, kCFNumberIntType, ctypes.byref(out))
    return out.value


class Capture:
    def __init__(self, label, jsonl):
        self.label, self.t0 = label, time.monotonic()
        self.out = open(jsonl, "a") if jsonl else None
        self.devices = []  # keep buffers and callbacks alive
        self.vendor = None

    def log(self, kind, **kw):
        ts = time.monotonic() - self.t0
        rec = {"t": round(ts, 4), "wall": round(time.time(), 4), "kind": kind, "label": self.label}
        rec.update(kw)
        if self.out:
            self.out.write(json.dumps(rec) + "\n"); self.out.flush()
        return ts

    def on_report(self, iface):
        def cb(ctx, result, sender, rtype, rid, report, length):
            data = bytes(report[:length])
            if iface == 3:
                if data and data[0] != 0x55 and rid == 0x55 and length == 63:
                    data = b"\x55" + data  # normalise to the Linux layout
                pt = au05.parse_report(data)
                d = au05.describe(pt)
                ts = self.log("if3", raw=data.hex(), plain=pt.hex(), desc=d)
                if d != "HEARTBEAT-ECHO":
                    print("%9.3f if3 %-40s %s" % (ts, d, au05.trim(pt)), flush=True)
            else:
                ts = self.log("if%d" % iface, raw=data.hex(), report_id=rid)
                print("%9.3f if%d id=%d %s" % (ts, iface, rid, data.hex(" ")), flush=True)
        return ReportCB(cb)

    def open_all(self):
        matching = iok.IOServiceMatching(b"IOHIDDevice")
        cf.CFDictionarySetValue(matching, cfstr("VendorID"), cfnum(VID))
        cf.CFDictionarySetValue(matching, cfstr("ProductID"), cfnum(PID))
        it = U32(0)
        if iok.IOServiceGetMatchingServices(0, matching, ctypes.byref(it)) != 0:
            sys.exit("IOServiceGetMatchingServices failed")
        rl = cf.CFRunLoopGetCurrent()
        svc = iok.IOIteratorNext(it.value)
        while svc:
            dev = iok.IOHIDDeviceCreate(None, svc)
            page = prop_int(dev, "PrimaryUsagePage") or 0
            iface = 3 if page == VENDOR_PAGE else 2
            rc = iok.IOHIDDeviceOpen(dev, 0)  # 0 = non-exclusive
            if rc != 0:
                print("# cannot open usage page 0x%04x: 0x%08x" % (page, rc & 0xFFFFFFFF), flush=True)
            elif iface == 2 and any(d[1] == 2 for d in self.devices):
                pass  # one handle on interface 2 is enough (several collections enumerate)
            else:
                buf = (ctypes.c_uint8 * 128)()
                cb = self.on_report(iface)
                iok.IOHIDDeviceRegisterInputReportCallback(dev, buf, 128, cb, None)
                iok.IOHIDDeviceScheduleWithRunLoop(dev, rl, kCFRunLoopDefaultMode)
                self.devices.append((dev, iface, buf, cb))
                if iface == 3:
                    self.vendor = dev
                print("# opened if%d (usage page 0x%04x)" % (iface, page), flush=True)
            iok.IOObjectRelease(svc)
            svc = iok.IOIteratorNext(it.value)
        iok.IOObjectRelease(it.value)
        if not self.vendor:
            sys.exit("AU05 vendor channel not found or not openable")

    def send_get(self, plain):
        if len(plain) > 3 and plain[3] != 0x01 and plain[0] != 0x06:
            raise SystemExit("refusing non-GET frame")
        wire = au05.build_report(plain)
        arr = (ctypes.c_uint8 * 64).from_buffer_copy(wire)
        rc = iok.IOHIDDeviceSetReport(self.vendor, kOutput, 0x55, arr, 64)
        self.log("tx", plain=plain.hex(" "), rc=rc)
        return rc

    def run(self, seconds, poll=0.0):
        end = time.monotonic() + seconds if seconds else None
        next_poll = time.monotonic()
        try:
            while end is None or time.monotonic() < end:
                if poll and time.monotonic() >= next_poll:
                    self.send_get(bytes.fromhex("010b8801"))
                    next_poll = time.monotonic() + poll
                cf.CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, False)
        except KeyboardInterrupt:
            pass
        finally:
            for dev, *_ in self.devices:
                iok.IOHIDDeviceClose(dev, 0)


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd")
    sub.required = True
    c = sub.add_parser("capture")
    c.add_argument("--seconds", type=float, default=30)
    c.add_argument("--poll-lighting", type=float, default=0.0, metavar="SECS")
    c.add_argument("--jsonl")
    c.add_argument("--label", default="")
    q = sub.add_parser("query")
    q.add_argument("hex", nargs="+")
    a = ap.parse_args()
    if a.cmd == "capture":
        cap = Capture(a.label, a.jsonl)
        cap.open_all()
        print("# capturing (poll-lighting=%s)" % a.poll_lighting, flush=True)
        cap.run(a.seconds, a.poll_lighting)
    else:
        cap = Capture("query", None)
        cap.open_all()
        print("# send rc=%d" % cap.send_get(bytes.fromhex("".join(a.hex))), flush=True)
        cap.run(1.0)


if __name__ == "__main__":
    main()
