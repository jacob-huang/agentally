// Siri Remote pairing helper for macOS (CoreBluetooth), run by
// `agentally device setup siri_remote` from Agentally.app's Contents/MacOS.
// Prints JSON lines.
//
//   swiftc -O -o agentally-siri-pair packaging/macos/agentally-siri-pair.swift \
//     -Xlinker -sectcreate -Xlinker __TEXT -Xlinker __info_plist \
//     -Xlinker packaging/macos/agentally-siri-pair.plist
//   ./agentally-siri-pair [--seconds N] [--rssi -65] [--exit-when-paired]
//
// In pairing mode (Back + Volume Up for ~5 s) the remote advertises with no
// name from an address that changes every ~20 s, so picking it from the
// Bluetooth settings list is a race. This waits for its advertisement (Apple
// manufacturer data 07 0d .. 14 03, i.e. product 0x0314), connects at once,
// and reads every readable characteristic and subscribes to every notifying
// one; the first that needs encryption makes macOS pair (Just Works).
// CoreBluetooth needs the Bluetooth permission, of Terminal when run from it.
//
// Exit status: 2 Bluetooth access not allowed, 3 Bluetooth off or missing.
// With --exit-when-paired: 0 once the Battery Level subscription succeeds
// (which needs the bond), printing {"event":"paired"}; 1 if that does not
// happen in time.
import CoreBluetooth
import Foundation

let args = Array(CommandLine.arguments.dropFirst())
func option(_ name: String, _ fallback: Double) -> Double {
    if let i = args.firstIndex(of: name), i + 1 < args.count, let v = Double(args[i + 1]) { return v }
    return fallback
}
let seconds = option("--seconds", 90)
let minRSSI = Int(option("--rssi", -65))
let exitWhenPaired = args.contains("--exit-when-paired")
let batteryLevel = CBUUID(string: "2A19")

func emit(_ o: [String: Any]) {
    var o = o
    o["t"] = String(format: "%.3f", Date().timeIntervalSince1970)
    if let data = try? JSONSerialization.data(withJSONObject: o, options: [.sortedKeys]),
       let s = String(data: data, encoding: .utf8) { print(s); fflush(stdout) }
}

func hex(_ d: Data?) -> String { d.map { $0.map { String(format: "%02x", $0) }.joined(separator: " ") } ?? "" }

/// Apple manufacturer data from a remote in pairing mode: 4c 00 | 07 0d | 02 | 14 03 ...
func isSiriRemote(_ adv: [String: Any]) -> Bool {
    guard let m = adv[CBAdvertisementDataManufacturerDataKey] as? Data, m.count >= 7 else { return false }
    let b = [UInt8](m)
    return b[0] == 0x4c && b[1] == 0x00 && b[2] == 0x07 && b[3] == 0x0d && b[4] == 0x02 && b[5] == 0x14 && b[6] == 0x03
}

final class Pairer: NSObject, CBCentralManagerDelegate, CBPeripheralDelegate {
    var central: CBCentralManager!
    var target: CBPeripheral?
    var seen = Set<UUID>()

    override init() {
        super.init()
        central = CBCentralManager(delegate: self, queue: nil)
    }

    func scan() {
        central.scanForPeripherals(withServices: nil, options: [CBCentralManagerScanOptionAllowDuplicatesKey: true])
        emit(["event": "scanning", "hint": "hold Back + Volume Up on the remote for ~5 s"])
    }

    func centralManagerDidUpdateState(_ c: CBCentralManager) {
        let names: [CBManagerState: String] = [.poweredOn: "on", .poweredOff: "off", .unauthorized: "unauthorized",
                                               .unsupported: "unsupported", .resetting: "resetting", .unknown: "unknown"]
        emit(["event": "bluetooth", "state": names[c.state] ?? "?"])
        if c.state == .poweredOn { scan() }
        if c.state == .unauthorized {
            emit(["event": "error", "hint": "allow Terminal in System Settings > Privacy & Security > Bluetooth, then rerun"])
            exit(2)
        }
        if c.state == .poweredOff || c.state == .unsupported {
            emit(["event": "error", "hint": "turn Bluetooth on, then rerun"])
            exit(3)
        }
    }

    func centralManager(_ c: CBCentralManager, didDiscover p: CBPeripheral,
                        advertisementData adv: [String: Any], rssi: NSNumber) {
        guard target == nil, isSiriRemote(adv) else { return }
        if seen.insert(p.identifier).inserted {
            emit(["event": "found", "id": p.identifier.uuidString, "rssi": rssi.intValue,
                  "manufacturer": hex(adv[CBAdvertisementDataManufacturerDataKey] as? Data)])
        }
        guard rssi.intValue >= minRSSI else { return }
        target = p
        c.stopScan()
        emit(["event": "connecting", "id": p.identifier.uuidString, "rssi": rssi.intValue])
        c.connect(p, options: nil)
    }

    func centralManager(_ c: CBCentralManager, didConnect p: CBPeripheral) {
        emit(["event": "connected", "id": p.identifier.uuidString])
        p.delegate = self
        p.discoverServices(nil)
    }

    func centralManager(_ c: CBCentralManager, didFailToConnect p: CBPeripheral, error: Error?) {
        emit(["event": "connect_failed", "error": error?.localizedDescription ?? ""])
        target = nil
        scan()
    }

    func centralManager(_ c: CBCentralManager, didDisconnectPeripheral p: CBPeripheral, error: Error?) {
        emit(["event": "disconnected", "error": error?.localizedDescription ?? ""])
    }

    func peripheral(_ p: CBPeripheral, didDiscoverServices error: Error?) {
        if let error { emit(["event": "services_error", "error": error.localizedDescription]) }
        for s in p.services ?? [] {
            emit(["event": "service", "uuid": s.uuid.uuidString])
            p.discoverCharacteristics(nil, for: s)
        }
    }

    func peripheral(_ p: CBPeripheral, didDiscoverCharacteristicsFor s: CBService, error: Error?) {
        for ch in s.characteristics ?? [] {
            emit(["event": "characteristic", "service": s.uuid.uuidString, "uuid": ch.uuid.uuidString,
                  "properties": ch.properties.rawValue])
            if ch.properties.contains(.read) { p.readValue(for: ch) }
            if ch.properties.contains(.notify) || ch.properties.contains(.indicate) { p.setNotifyValue(true, for: ch) }
        }
    }

    func peripheral(_ p: CBPeripheral, didUpdateValueFor ch: CBCharacteristic, error: Error?) {
        emit(["event": "value", "uuid": ch.uuid.uuidString, "bytes": hex(ch.value),
              "error": error?.localizedDescription ?? ""])
    }

    func peripheral(_ p: CBPeripheral, didUpdateNotificationStateFor ch: CBCharacteristic, error: Error?) {
        emit(["event": "notify", "uuid": ch.uuid.uuidString, "on": ch.isNotifying,
              "error": error?.localizedDescription ?? ""])
        if exitWhenPaired && ch.uuid == batteryLevel && error == nil && ch.isNotifying {
            emit(["event": "paired"])
            exit(0)
        }
    }
}

let pairer = Pairer()
RunLoop.main.run(until: Date(timeIntervalSinceNow: seconds))
emit(["event": "done", "paired_target": pairer.target?.identifier.uuidString ?? ""])
if exitWhenPaired { exit(1) }
