// Siri Remote capture tool for macOS (IOHIDManager), for step 4 of the
// multi-device design. Prints JSON lines.
//
//   swift tools/siriremote_mac.swift list              # Apple HID devices and their elements
//   swift tools/siriremote_mac.swift capture [--seize] [--seconds N]
//
// `capture` logs every input value (usage page, usage, value) and every raw
// input report of the Siri Remote (product 0x0314): vendor 0x004C over
// Bluetooth, 0x05AC over USB (Lightning cable). With --seize it opens them
// exclusively, to check that their keys (volume, play/pause) stop reaching
// the system (they don't: see docs/devices/SIRI_REMOTE.md). Run it from
// Terminal with the Input Monitoring permission; started over SSH it opens
// the devices but receives nothing.
import Foundation
import IOKit.hid

let args = CommandLine.arguments.dropFirst()
let mode = args.first ?? "list"
let seize = args.contains("--seize")
var seconds = 60.0
if let i = args.firstIndex(of: "--seconds"), args.index(after: i) < args.endIndex,
   let s = Double(args[args.index(after: i)]) { seconds = s }

func prop(_ d: IOHIDDevice, _ k: String) -> Any? { IOHIDDeviceGetProperty(d, k as CFString) }
func num(_ d: IOHIDDevice, _ k: String) -> Int { (prop(d, k) as? NSNumber)?.intValue ?? -1 }
func str(_ d: IOHIDDevice, _ k: String) -> String { (prop(d, k) as? String) ?? "" }

func emit(_ o: [String: Any]) {
    var o = o
    o["t"] = String(format: "%.3f", Date().timeIntervalSince1970)
    if let data = try? JSONSerialization.data(withJSONObject: o, options: [.sortedKeys]),
       let s = String(data: data, encoding: .utf8) { print(s); fflush(stdout) }
}

func describe(_ d: IOHIDDevice) -> [String: Any] {
    [
        "product": str(d, kIOHIDProductKey), "vendor": num(d, kIOHIDVendorIDKey),
        "product_id": num(d, kIOHIDProductIDKey), "transport": str(d, kIOHIDTransportKey),
        "usage_page": num(d, kIOHIDPrimaryUsagePageKey), "usage": num(d, kIOHIDPrimaryUsageKey),
        "battery": prop(d, "BatteryPercent").map { "\($0)" } ?? "none",
    ]
}

let mgr = IOHIDManagerCreate(kCFAllocatorDefault, IOOptionBits(kIOHIDOptionsTypeNone))
IOHIDManagerSetDeviceMatchingMultiple(mgr, [
    [kIOHIDVendorIDKey: 0x004C, kIOHIDProductIDKey: 0x0314],
    [kIOHIDVendorIDKey: 0x05AC, kIOHIDProductIDKey: 0x0314],
] as CFArray)

if mode == "list" {
    IOHIDManagerOpen(mgr, IOOptionBits(kIOHIDOptionsTypeNone))
    let set = IOHIDManagerCopyDevices(mgr) as? Set<IOHIDDevice> ?? []
    for d in set {
        var o = describe(d)
        if let els = IOHIDDeviceCopyMatchingElements(d, nil, IOOptionBits(kIOHIDOptionsTypeNone)) as? [IOHIDElement] {
            o["inputs"] = els.filter { IOHIDElementGetType($0).rawValue <= 3 && IOHIDElementGetUsage($0) != 0 }
                .map { String(format: "%x:%x", IOHIDElementGetUsagePage($0), IOHIDElementGetUsage($0)) }
        }
        emit(o)
    }
    exit(0)
}

var buffers: [UnsafeMutablePointer<UInt8>] = []
let opened: IOHIDDeviceCallback = { _, _, _, d in
    var o = describe(d); o["event"] = "attached"; emit(o)
    let r = IOHIDDeviceOpen(d, IOOptionBits(seize ? kIOHIDOptionsTypeSeizeDevice : kIOHIDOptionsTypeNone))
    emit(["event": "device_open", "seize": seize, "result": String(format: "0x%08x", r)])
    let buf = UnsafeMutablePointer<UInt8>.allocate(capacity: 256)
    buffers.append(buf)
    let ctx = UnsafeMutableRawPointer(Unmanaged.passUnretained(d).toOpaque())
    IOHIDDeviceRegisterInputReportCallback(d, buf, 256, { ctx, _, _, _, id, report, len in
        let d = Unmanaged<IOHIDDevice>.fromOpaque(ctx!).takeUnretainedValue()
        let bytes = (0..<len).map { String(format: "%02x", report[$0]) }.joined(separator: " ")
        emit(["event": "report", "transport": str(d, kIOHIDTransportKey),
              "usage_page": num(d, kIOHIDPrimaryUsagePageKey), "id": Int(id), "bytes": bytes])
    }, ctx)
}
IOHIDManagerRegisterDeviceMatchingCallback(mgr, opened, nil)
IOHIDManagerRegisterDeviceRemovalCallback(mgr, { _, _, _, d in
    var o = describe(d); o["event"] = "removed"; emit(o)
}, nil)
IOHIDManagerRegisterInputValueCallback(mgr, { _, _, _, v in
    let e = IOHIDValueGetElement(v)
    let d = IOHIDElementGetDevice(e)
    emit(["event": "value", "transport": str(d, kIOHIDTransportKey), "page": String(format: "0x%x", IOHIDElementGetUsagePage(e)),
          "usage": String(format: "0x%x", IOHIDElementGetUsage(e)), "value": IOHIDValueGetIntegerValue(v)])
}, nil)
// Input Monitoring: without it macOS opens the devices but delivers no input.
let access = IOHIDCheckAccess(kIOHIDRequestTypeListenEvent)
emit(["event": "input_monitoring", "access": access == kIOHIDAccessTypeGranted ? "granted"
      : access == kIOHIDAccessTypeDenied ? "denied" : "unknown"])
if access != kIOHIDAccessTypeGranted {
    emit(["event": "input_monitoring_request", "granted": IOHIDRequestAccess(kIOHIDRequestTypeListenEvent)])
}
IOHIDManagerScheduleWithRunLoop(mgr, CFRunLoopGetCurrent(), CFRunLoopMode.defaultMode.rawValue)
let r = IOHIDManagerOpen(mgr, IOOptionBits(kIOHIDOptionsTypeNone))
emit(["event": "open", "result": String(format: "0x%08x", r), "seize": seize])
CFRunLoopRunInMode(CFRunLoopMode.defaultMode, seconds, false)
