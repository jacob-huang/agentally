//! The Siri Remote on Linux, through BlueZ over D-Bus.
//!
//! The kernel makes no input device for the remote (its HID report map is a
//! vendor facade), so its buttons come as GATT notifications of report
//! `0xFB`, which BlueZ publishes as `Value` changes of that characteristic.
//! The remote sends nothing until the host writes the enable feature report,
//! which goes through the remote's `hidraw` node (BlueZ forwards it over
//! GATT); the udev rule lets the desktop user write it. Both are repeated
//! after every reconnect, and the remote reconnects about every 15 s when
//! idle. Nothing is grabbed: the remote never reaches the desktop on Linux.
//! See `docs/devices/SIRI_REMOTE.md`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use agentally_api::devices::{self, DeviceKind};
use agentally_api::{AgentState, Battery, Status};
use agentally_hid::FeatureError;
use zbus::blocking::{fdo::DBusProxy, Connection, MessageIterator, Proxy};
use zbus::fdo::ManagedObjects;
use zbus::message::Type;
use zbus::proxy::{CacheProperties, MethodFlags};
use zbus::zvariant::{DynamicDeserialize, DynamicType, OwnedObjectPath, OwnedValue, Value};
use zbus::MatchRule;

use crate::device::Settings;
use crate::driver::{Driver, Input, POLL};
use crate::hub::Hub;
use crate::siri_remote::{self as remote, Link, LinkAction, LinkEvent};

const BLUEZ: &str = "org.bluez";
const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";
const CHARACTERISTIC: &str = "org.bluez.GattCharacteristic1";
const DESCRIPTOR: &str = "org.bluez.GattDescriptor1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";
/// HID Report characteristic.
const REPORT_UUID: &str = "00002a4d-0000-1000-8000-00805f9b34fb";
/// Report Reference descriptor.
const REPORT_REFERENCE_UUID: &str = "00002908-0000-1000-8000-00805f9b34fb";
const MODALIAS: &str = "bluetooth:v004Cp0314";
/// Report type of an input report in a Report Reference.
const INPUT: u8 = 1;

/// The `hidraw` node shows up shortly after the link; the enable is tried
/// this often, for this long after each connect.
const ENABLE_EVERY: Duration = Duration::from_millis(500);
const ENABLE_FOR: Duration = Duration::from_secs(5);

const NO_ACCESS: &str = "cannot enable the Apple TV Siri Remote: no access to its hidraw node \
     (update or reinstall agentally — install.sh users: re-run ./install.sh — then \
     reconnect the remote)";
const LOST: &str = "Apple TV Siri Remote: lost the Bluetooth service";

/// Whether a BlueZ `Modalias` is the Siri Remote (A2540).
pub fn is_remote_modalias(m: &str) -> bool {
    m.starts_with(MODALIAS)
}

/// A Report Reference descriptor's value as (report id, report type);
/// type 1 is input, 3 feature.
pub fn report_reference(value: &[u8]) -> Option<(u8, u8)> {
    match *value {
        [id, kind] => Some((id, kind)),
        _ => None,
    }
}

fn prop<'a>(
    objects: &'a ManagedObjects,
    path: &str,
    iface: &str,
    name: &str,
) -> Option<&'a Value<'static>> {
    let (_, ifaces) = objects.iter().find(|(p, _)| p.as_str() == path)?;
    let (_, props) = ifaces.iter().find(|(i, _)| i.as_str() == iface)?;
    props.get(name).map(|v| &**v)
}

fn flag(objects: &ManagedObjects, path: &str, iface: &str, name: &str) -> bool {
    matches!(prop(objects, path, iface, name), Some(Value::Bool(true)))
}

fn text<'a>(objects: &'a ManagedObjects, path: &str, iface: &str, name: &str) -> Option<&'a str> {
    match prop(objects, path, iface, name)? {
        Value::Str(s) => Some(s.as_str()),
        _ => None,
    }
}

/// A byte array (`ay`).
fn bytes(v: &Value) -> Option<Vec<u8>> {
    match v {
        Value::Array(a) => a.iter().map(|b| u8::try_from(b).ok()).collect(),
        _ => None,
    }
}

/// The paired remote as BlueZ lists it.
#[derive(Debug, PartialEq, Eq)]
struct Remote {
    path: OwnedObjectPath,
    connected: bool,
    /// Connected with its GATT services known (notifications can be set up).
    usable: bool,
    battery: Option<u8>,
}

/// The state of the device at `path`.
fn remote_at(objects: &ManagedObjects, path: &OwnedObjectPath) -> Remote {
    let connected = flag(objects, path, DEVICE, "Connected");
    Remote {
        path: path.clone(),
        connected,
        usable: connected && flag(objects, path, DEVICE, "ServicesResolved"),
        battery: match prop(objects, path, BATTERY, "Percentage") {
            Some(Value::U8(b)) => Some(*b),
            _ => None,
        },
    }
}

/// The paired Siri Remote among BlueZ's objects, a connected one first.
fn find_remote(objects: &ManagedObjects) -> Option<Remote> {
    let mut found: Vec<Remote> = objects
        .keys()
        .filter(|p| {
            flag(objects, p, DEVICE, "Paired")
                && text(objects, p, DEVICE, "Modalias").is_some_and(is_remote_modalias)
        })
        .map(|p| remote_at(objects, p))
        .collect();
    found.sort_by_key(|r| (!r.connected, r.path.to_string()));
    found.into_iter().next()
}

/// Every paired Siri Remote with the adapter it is paired on (the device's
/// parent path), for unpairing.
fn paired_remotes(objects: &ManagedObjects) -> Vec<(OwnedObjectPath, OwnedObjectPath)> {
    let mut out: Vec<_> = objects
        .keys()
        .filter(|p| {
            flag(objects, p, DEVICE, "Paired")
                && text(objects, p, DEVICE, "Modalias").is_some_and(is_remote_modalias)
        })
        .filter_map(|p| {
            let (adapter, _) = p.as_str().rsplit_once('/')?;
            Some((OwnedObjectPath::try_from(adapter).ok()?, p.clone()))
        })
        .collect();
    out.sort_by(|a, b| a.1.as_str().cmp(b.1.as_str()));
    out
}

/// The adapter a device of BlueZ's is under (its parent path).
fn adapter_of(device: &OwnedObjectPath) -> Option<String> {
    let (adapter, _) = device.as_str().rsplit_once('/')?;
    Some(adapter.to_owned())
}

/// Whether BlueZ's answer lists the adapter the remote was last found under
/// (`adapter`; any adapter when it was never found) and no paired remote.
/// No answer (bluetoothd stopped, Bluetooth off, the bus gone) is not
/// "unpaired", and neither is one without that adapter (a dongle unplugged,
/// another adapter still there, bluetoothd still starting): the remote
/// would be forgotten for a restart of the service.
fn unpaired_answer(objects: &zbus::Result<ManagedObjects>, adapter: Option<&str>) -> bool {
    matches!(objects, Ok(o)
        if o.iter().any(|(p, i)| {
            i.keys().any(|k| k.as_str() == "org.bluez.Adapter1")
                && adapter.is_none_or(|a| p.as_str() == a)
        }) && find_remote(o).is_none())
}

/// The device's HID report characteristics, each with its Report Reference
/// descriptor and that descriptor's value if BlueZ has it already.
fn report_descriptors(
    objects: &ManagedObjects,
    device: &str,
) -> Vec<(OwnedObjectPath, OwnedObjectPath, Option<Vec<u8>>)> {
    // `<device>/serviceXXXX/charYYYY/descZZZZ`
    let below = |p: &str, parent: &str| {
        p.strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('/'))
    };
    let child = |p: &str, parent: &str| {
        p.strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('/') && !rest[1..].contains('/'))
    };
    let mut out = Vec::new();
    for c in objects.keys() {
        if !below(c, device) || text(objects, c, CHARACTERISTIC, "UUID") != Some(REPORT_UUID) {
            continue;
        }
        for d in objects.keys() {
            if child(d, c) && text(objects, d, DESCRIPTOR, "UUID") == Some(REPORT_REFERENCE_UUID) {
                let cached = prop(objects, d, DESCRIPTOR, "Value").and_then(bytes);
                out.push((c.clone(), d.clone(), cached));
            }
        }
    }
    out.sort_by(|a, b| (a.0.as_str(), a.1.as_str()).cmp(&(b.0.as_str(), b.1.as_str())));
    out
}

fn managed_objects(bus: &Connection) -> zbus::Result<ManagedObjects> {
    call(bus, "/", OBJECT_MANAGER, "GetManagedObjects", &())
}

/// The button characteristic (report 0xFB, input) of the device.
fn find_buttons(
    bus: &Connection,
    objects: &ManagedObjects,
    device: &str,
) -> Option<OwnedObjectPath> {
    report_descriptors(objects, device)
        .into_iter()
        .find(|(_, d, cached)| {
            let value = cached
                .clone()
                .filter(|v| report_reference(v).is_some())
                .or_else(|| read_value(bus, d).ok());
            value.as_deref().and_then(report_reference) == Some((remote::REPORT_BUTTONS, INPUT))
        })
        .map(|(c, _, _)| c)
}

fn read_value(bus: &Connection, descriptor: &str) -> zbus::Result<Vec<u8>> {
    let options: HashMap<&str, Value> = HashMap::new();
    call(bus, descriptor, DESCRIPTOR, "ReadValue", &(options,))
}

/// Calls a BlueZ method.
fn call<B, R>(bus: &Connection, path: &str, iface: &str, method: &str, body: &B) -> zbus::Result<R>
where
    B: serde::Serialize + DynamicType,
    R: for<'d> DynamicDeserialize<'d>,
{
    call_on(bus, BLUEZ, path, iface, method, body)
}

/// Calls a method without D-Bus activation: where the service is stopped
/// (BlueZ installed but not running, or stopped by the user), asking every
/// half second whether the remote is there must not start it.
fn call_on<B, R>(
    bus: &Connection,
    service: &str,
    path: &str,
    iface: &str,
    method: &str,
    body: &B,
) -> zbus::Result<R>
where
    B: serde::Serialize + DynamicType,
    R: for<'d> DynamicDeserialize<'d>,
{
    let proxy: Proxy = zbus::blocking::proxy::Builder::new(bus)
        .destination(service)?
        .path(path)?
        .interface(iface)?
        .cache_properties(CacheProperties::No)
        .build()?;
    proxy
        .call_with_flags(method, MethodFlags::NoAutoStart.into(), body)?
        .ok_or_else(|| zbus::Error::Failure(format!("{method}: no reply")))
}

/// Whether the system bus connection is broken after `e`, so the next
/// call needs a new one.
/// An error reply (bluetoothd not running: `ServiceUnknown`) leaves the
/// connection as it was.
fn bus_broken(e: &zbus::Error) -> bool {
    matches!(
        e,
        zbus::Error::InputOutput(_)
            | zbus::Error::Connection(..)
            | zbus::Error::Handshake(_)
            | zbus::Error::Address(_)
    )
}

/// Whether `InterfacesRemoved` for `object` takes away the remote at
/// `device` (a `bluetoothctl remove`).
fn removed(device: &str, object: &str, interfaces: &[String]) -> bool {
    object == device && interfaces.iter().any(|i| i == DEVICE)
}

/// The battery level that `InterfacesAdded` for `object` brings to the
/// remote at `device`: BlueZ adds `Battery1` a moment after the services
/// resolve, announcing it here rather than as a property change.
fn added_battery(
    device: &str,
    object: &str,
    interfaces: &HashMap<String, HashMap<String, OwnedValue>>,
) -> Option<u8> {
    if object != device {
        return None;
    }
    match interfaces.get(BATTERY)?.get("Percentage").map(|v| &**v) {
        Some(Value::U8(p)) => Some(*p),
        _ => None,
    }
}

/// Whether a `Device1` change unpairs the remote.
fn unpaired(changed: &HashMap<String, OwnedValue>) -> bool {
    matches!(
        changed.get("Paired").map(|v| &**v),
        Some(Value::Bool(false))
    )
}

/// What the watcher thread tells the driver.
enum Watch {
    Link(LinkEvent),
    /// The button characteristic, found again before each connect.
    Buttons(Option<OwnedObjectPath>),
}

/// Follows the remote's properties until the connection closes, BlueZ
/// leaves the bus, or the remote is removed or unpaired (a re-pair gives it
/// a new object, which the driver's next open finds); dropping `tx` then
/// tells the driver.
fn watch(bus: Connection, device: OwnedObjectPath, tx: Sender<Watch>) {
    if let Err(e) = watch_until_lost(&bus, &device, &tx) {
        if !bus.is_closed() {
            log!("Siri Remote: {e}");
        }
    }
}

fn watch_until_lost(
    bus: &Connection,
    device: &OwnedObjectPath,
    tx: &Sender<Watch>,
) -> zbus::Result<()> {
    let changes = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(BLUEZ)?
        .interface(PROPERTIES)?
        .member("PropertiesChanged")?
        .path_namespace(device.as_str())?
        .build();
    let owner = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .arg(0, BLUEZ)?
        .build();
    let gone = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(BLUEZ)?
        .interface(OBJECT_MANAGER)?
        .member("InterfacesRemoved")?
        .build();
    let added = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(BLUEZ)?
        .interface(OBJECT_MANAGER)?
        .member("InterfacesAdded")?
        .build();
    // Subscribed before the first read, so no change falls in between.
    let messages = MessageIterator::from(bus);
    let dbus = DBusProxy::new(bus)?;
    dbus.add_match_rule(changes.clone())?;
    dbus.add_match_rule(owner.clone())?;
    dbus.add_match_rule(gone.clone())?;
    dbus.add_match_rule(added.clone())?;

    let send = |w: Watch| tx.send(w).is_ok();
    // Battery and the button characteristic, read again on each connect.
    let snapshot = |buttons: &mut Option<OwnedObjectPath>| -> zbus::Result<Vec<Watch>> {
        let objects = managed_objects(bus)?;
        let mut out = Vec::new();
        if let Some(b) = remote_at(&objects, device).battery {
            out.push(Watch::Link(LinkEvent::Battery(b)));
        }
        *buttons = find_buttons(bus, &objects, device);
        out.push(Watch::Buttons(buttons.clone()));
        Ok(out)
    };

    // Connected, and connected with its services resolved: the remote is
    // usable (and reported connected) only with both.
    let r = remote_at(&managed_objects(bus)?, device);
    let (mut connected, mut resolved) = (r.connected, r.usable);
    let mut usable = false;
    let mut buttons: Option<OwnedObjectPath> = None;
    if !sync(
        &mut usable,
        connected && resolved,
        &mut buttons,
        &snapshot,
        &send,
    )? {
        return Ok(());
    }
    for msg in messages {
        let msg = msg?;
        if owner.matches(&msg)? {
            return Ok(());
        }
        if gone.matches(&msg)? {
            let (object, interfaces): (OwnedObjectPath, Vec<String>) = msg.body().deserialize()?;
            if removed(device.as_str(), object.as_str(), &interfaces) {
                return Ok(());
            }
            continue;
        }
        if added.matches(&msg)? {
            let (object, interfaces): (
                OwnedObjectPath,
                HashMap<String, HashMap<String, OwnedValue>>,
            ) = msg.body().deserialize()?;
            if let Some(b) = added_battery(device.as_str(), object.as_str(), &interfaces) {
                if !send(Watch::Link(LinkEvent::Battery(b))) {
                    return Ok(());
                }
            }
            continue;
        }
        if changes.matches(&msg)? {
            let path = msg
                .header()
                .path()
                .map(|p| p.to_string())
                .unwrap_or_default();
            let (iface, changed, _): (String, HashMap<String, OwnedValue>, Vec<String>) =
                msg.body().deserialize()?;
            let get = |name: &str| changed.get(name).map(|v| &**v);
            match iface.as_str() {
                DEVICE if path == device.as_str() => {
                    if unpaired(&changed) {
                        return Ok(());
                    }
                    if let Some(Value::Bool(c)) = get("Connected") {
                        connected = *c;
                    }
                    if let Some(Value::Bool(r)) = get("ServicesResolved") {
                        resolved = *r;
                    }
                }
                BATTERY if path == device.as_str() => {
                    if let Some(Value::U8(b)) = get("Percentage") {
                        if !send(Watch::Link(LinkEvent::Battery(*b))) {
                            return Ok(());
                        }
                    }
                }
                CHARACTERISTIC if buttons.as_deref().is_some_and(|b| b.as_str() == path) => {
                    let report = get("Value").and_then(bytes);
                    if let Some(b) = report.as_deref().and_then(remote::buttons) {
                        if !send(Watch::Link(LinkEvent::Report(b))) {
                            return Ok(());
                        }
                    }
                }
                _ => {}
            }
        }
        if !sync(
            &mut usable,
            connected && resolved,
            &mut buttons,
            &snapshot,
            &send,
        )? {
            return Ok(());
        }
    }
    Ok(())
}

/// Tells the driver when the remote becomes usable or stops being so.
/// `false` once the driver is gone.
fn sync(
    usable: &mut bool,
    now: bool,
    buttons: &mut Option<OwnedObjectPath>,
    snapshot: &impl Fn(&mut Option<OwnedObjectPath>) -> zbus::Result<Vec<Watch>>,
    send: &impl Fn(Watch) -> bool,
) -> zbus::Result<bool> {
    if *usable == now {
        return Ok(true);
    }
    *usable = now;
    if now {
        for w in snapshot(buttons)? {
            if !send(w) {
                return Ok(false);
            }
        }
    }
    Ok(send(Watch::Link(LinkEvent::Connected(now))))
}

/// Feeds one batch from the watcher to the link, appending its inputs, and
/// returns what to do next: nothing unless the batch leaves the remote
/// connected (a connect and a disconnect in one batch ask for nothing).
fn feed(
    link: &mut Link,
    batch: Vec<Watch>,
    buttons: &mut Option<OwnedObjectPath>,
    now: Instant,
    out: &mut Vec<Input>,
) -> Vec<LinkAction> {
    let mut actions = Vec::new();
    for w in batch {
        match w {
            Watch::Buttons(b) => *buttons = b,
            Watch::Link(ev) => link.on(ev, now, out, &mut actions),
        }
    }
    if !link.connected() {
        actions.clear();
    }
    actions
}

/// What a logged failure was about (see [`SiriRemote::note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Open,
    Subscribe,
    Enable,
}

/// Retrying the enable after a connect.
struct Enable {
    until: Instant,
    next: Instant,
}

/// One open remote: the watcher thread and what the driver keeps of it.
struct Open {
    bus: Connection,
    rx: Receiver<Watch>,
    thread: Option<JoinHandle<()>>,
    buttons: Option<OwnedObjectPath>,
    notifying: Option<OwnedObjectPath>,
    enable: Option<Enable>,
}

pub struct SiriRemote {
    stop: Arc<AtomicBool>,
    /// For asking BlueZ whether the remote is there while not open.
    bus: Option<Connection>,
    open: Option<Open>,
    link: Link,
    device_error: Option<String>,
    /// BlueZ answered at the last look and lists no paired remote.
    unpaired: bool,
    /// The adapter the remote was last found under, for `unpaired`.
    adapter: Option<String>,
    /// Failures already logged, by operation, so one that repeats on every
    /// idle reconnect is logged once; an operation's are forgotten when it
    /// succeeds.
    logged: Vec<(Op, String)>,
}

impl SiriRemote {
    pub fn new(stop: Arc<AtomicBool>) -> SiriRemote {
        SiriRemote {
            stop,
            bus: None,
            open: None,
            link: Link::default(),
            device_error: None,
            unpaired: false,
            adapter: None,
            logged: Vec::new(),
        }
    }

    /// For asking `present` only.
    pub fn probe() -> SiriRemote {
        SiriRemote::new(Arc::new(AtomicBool::new(false)))
    }

    /// Logs a failure of `op` unless it was logged since `op` last succeeded.
    fn note(&mut self, op: Op, line: String) {
        if !self.logged.iter().any(|(o, l)| *o == op && *l == line) {
            log!("{line}");
            self.logged.push((op, line));
        }
    }

    /// `op` succeeded: its failures are logged again should they recur.
    fn done(&mut self, op: Op) {
        self.logged.retain(|(o, _)| *o != op);
    }

    fn bus(&mut self) -> Option<&Connection> {
        if self.bus.is_none() {
            self.bus = Connection::system().ok();
        }
        self.bus.as_ref()
    }

    /// After a failed call: a new connection next time only if this one is
    /// broken. BlueZ not running keeps it (a new connection, and its
    /// executor thread, every probe would be waste).
    fn drop_broken_bus(&mut self, e: &zbus::Error) {
        if bus_broken(e) || self.bus.as_ref().is_some_and(|b| b.is_closed()) {
            self.bus = None;
        }
    }

    fn subscribe(&mut self) {
        let Some(o) = self.open.as_mut() else { return };
        let Some(path) = o.buttons.clone() else {
            self.note(
                Op::Subscribe,
                "Apple TV Siri Remote: its button characteristic was not found".into(),
            );
            return;
        };
        match call::<_, ()>(&o.bus, &path, CHARACTERISTIC, "StartNotify", &()) {
            Ok(()) => {
                o.notifying = Some(path);
                self.done(Op::Subscribe);
            }
            Err(e) => self.note(
                Op::Subscribe,
                format!("Apple TV Siri Remote: cannot subscribe to its buttons ({e})"),
            ),
        }
    }

    fn try_enable(&mut self, now: Instant) {
        let Some(o) = self.open.as_mut() else { return };
        let Some(r) = o.enable.as_mut() else { return };
        if now < r.next {
            return;
        }
        let e = match agentally_hid::send_feature(remote::VENDOR, remote::PRODUCT, &remote::ENABLE)
        {
            Ok(()) => {
                o.enable = None;
                self.device_error = None;
                self.done(Op::Enable);
                return;
            }
            Err(e) => e,
        };
        // Retried for a while: the node, and its permissions, come after the link.
        if now < r.until {
            r.next = now + ENABLE_EVERY;
            return;
        }
        o.enable = None;
        let line = match e {
            FeatureError::NoAccess(_) => NO_ACCESS.to_owned(),
            e => format!("cannot enable the Apple TV Siri Remote: {e}"),
        };
        self.device_error = Some(line.clone());
        self.note(Op::Enable, line);
    }

    /// A probe's view: whether BlueZ says the remote is connected now, fed
    /// to the link so idle reconnects (and BlueZ going away) are bridged
    /// the same way as for the open driver. Returns `present`.
    fn seen(&mut self, connected: bool, now: Instant) -> bool {
        let (mut inputs, mut actions) = (Vec::new(), Vec::new());
        self.link.on(
            LinkEvent::Connected(connected),
            now,
            &mut inputs,
            &mut actions,
        );
        self.link.present(now)
    }

    /// Ends the watcher and forgets the link (held controls were already
    /// reported lost or are released by the caller).
    fn close(&mut self) {
        if let Some(mut o) = self.open.take() {
            if let Some(path) = o.notifying.take() {
                let _: zbus::Result<()> = call(&o.bus, &path, CHARACTERISTIC, "StopNotify", &());
            }
            // Closing the shared connection ends the watcher's message loop.
            let _ = o.bus.close();
            if let Some(t) = o.thread.take() {
                let _ = t.join();
            }
        }
        self.bus = None;
        self.link = Link::default();
    }
}

impl Driver for SiriRemote {
    fn kind(&self) -> &'static DeviceKind {
        &devices::SIRI_REMOTE
    }

    /// Open: the link's answer, which bridges idle reconnects. Otherwise
    /// (probe) the same bridge over what BlueZ says now.
    fn present(&mut self) -> bool {
        let now = Instant::now();
        if self.open.is_none() {
            let objects = self.bus().map(managed_objects);
            if let Some(Err(e)) = &objects {
                self.drop_broken_bus(e);
            }
            let remote = match &objects {
                Some(Ok(o)) => find_remote(o),
                _ => None,
            };
            if let Some(r) = &remote {
                self.adapter = adapter_of(&r.path);
            }
            self.unpaired = objects
                .as_ref()
                .is_some_and(|o| unpaired_answer(o, self.adapter.as_deref()));
            // No BlueZ counts as disconnected, so the bridge runs out.
            let connected = remote.is_some_and(|r| r.connected);
            return self.seen(connected, now);
        }
        self.link.present(now)
    }

    fn open(&mut self, _hub: &Hub) -> Result<bool, String> {
        if self.open.is_some() {
            return Ok(true);
        }
        let Some(bus) = self.bus().cloned() else {
            self.note(Op::Open, "Apple TV Siri Remote: no system D-Bus".into());
            return Ok(false);
        };
        let objects = managed_objects(&bus);
        let remote = objects.as_ref().ok().and_then(find_remote);
        if let Some(r) = &remote {
            self.adapter = adapter_of(&r.path);
        }
        self.unpaired = unpaired_answer(&objects, self.adapter.as_deref());
        let remote = match objects {
            Ok(_) => remote,
            Err(e) => {
                self.drop_broken_bus(&e);
                self.note(
                    Op::Open,
                    format!("Apple TV Siri Remote: waiting for BlueZ ({e})"),
                );
                return Ok(false);
            }
        };
        let Some(remote) = remote else {
            self.note(
                Op::Open,
                "Apple TV Siri Remote: waiting for a paired remote".into(),
            );
            return Ok(false);
        };
        let (tx, rx) = mpsc::channel();
        let (b, path) = (bus.clone(), remote.path.clone());
        let thread = std::thread::Builder::new()
            .name("siri-remote".into())
            .spawn(move || watch(b, path, tx))
            .map_err(|e| format!("Apple TV Siri Remote: cannot start its watcher ({e})"))?;
        self.done(Op::Open);
        self.unpaired = false;
        log!("Siri Remote: following {}", remote.path);
        // A fresh link: the watcher reports the current state first.
        self.link = Link::default();
        self.open = Some(Open {
            bus,
            rx,
            thread: Some(thread),
            buttons: None,
            notifying: None,
            enable: None,
        });
        Ok(true)
    }

    fn is_open(&self) -> bool {
        self.open.is_some()
    }

    fn poll(&mut self, _hub: &Hub, now: Instant, out: &mut Vec<Input>) -> Result<(), String> {
        let Some(o) = self.open.as_mut() else {
            return Ok(());
        };
        let mut got = Vec::new();
        match o.rx.recv_timeout(POLL) {
            Ok(w) => {
                got.push(w);
                got.extend(o.rx.try_iter());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                self.close();
                return Err(LOST.into());
            }
        }
        let actions = feed(&mut self.link, got, &mut o.buttons, now, out);
        if !self.link.connected() {
            // The enable waits for the next connect, which asks again.
            o.enable = None;
            return Ok(());
        }
        if self.stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        for a in actions {
            match a {
                LinkAction::Enable => {
                    if let Some(o) = self.open.as_mut() {
                        o.enable = Some(Enable {
                            until: now + ENABLE_FOR,
                            next: now,
                        });
                    }
                }
                LinkAction::Subscribe => self.subscribe(),
            }
        }
        self.try_enable(now);
        Ok(())
    }

    fn configure(&mut self, _cfg: &agentally_config::Config, _settings: &Settings) {}

    fn show(&mut self, _cfg: &agentally_config::Config, _agent: AgentState) {}

    /// Connected: open and following a paired remote (the watcher runs), as
    /// the AU05 reports its receiver, not the key unit. The remote itself
    /// drops its link when idle; menus take `connected == false` for "no
    /// device" and hide the sessions.
    fn fill_status(&self, s: &mut Status) {
        s.connected = self.open.is_some();
        s.battery = self.link.battery().map(|p| Battery {
            millivolts: 0,
            percent: Some(p),
            charging: None,
        });
        s.device_error = self.device_error.clone();
    }

    fn release(&mut self, _hub: &Hub) {
        self.close();
    }

    /// Asks BlueZ to remove every paired remote from its adapter.
    fn unpair(&mut self) -> Result<(), String> {
        let name = self.kind().name;
        let fail = |e: &dyn std::fmt::Display| format!("cannot unpair the {name}: {e}");
        self.close();
        let Some(bus) = self.bus().cloned() else {
            return Err(fail(&"no system D-Bus"));
        };
        let objects = managed_objects(&bus).map_err(|e| {
            self.drop_broken_bus(&e);
            fail(&e)
        })?;
        for (adapter, device) in paired_remotes(&objects) {
            let removed: zbus::Result<()> = call(
                &bus,
                adapter.as_str(),
                "org.bluez.Adapter1",
                "RemoveDevice",
                &(device,),
            );
            removed.map_err(|e| fail(&e))?;
        }
        Ok(())
    }

    fn unpaired(&self) -> bool {
        self.unpaired
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::names::OwnedInterfaceName;

    #[test]
    fn modalias_matches_only_the_a2540() {
        assert!(is_remote_modalias("bluetooth:v004Cp0314d0001"));
        assert!(!is_remote_modalias("bluetooth:v004Cp0315d0001"));
        assert!(!is_remote_modalias("usb:v05ACp0314d0001"));
    }

    #[test]
    fn report_reference_reads_id_and_type() {
        assert_eq!(report_reference(&[0xFB, 0x01]), Some((0xFB, 1)));
        assert_eq!(report_reference(&[0xF0, 0x03]), Some((0xF0, 3)));
        assert_eq!(report_reference(&[]), None);
    }

    #[test]
    fn note_logs_each_failure_once_until_it_succeeds() {
        let mut r = SiriRemote::probe();
        let (a, b) = ("failure a".to_owned(), "failure b".to_owned());
        // Two failures that alternate on every reconnect: each logged once.
        for _ in 0..3 {
            r.note(Op::Enable, a.clone());
            r.note(Op::Subscribe, b.clone());
            r.note(Op::Enable, b.clone());
        }
        assert_eq!(
            r.logged,
            [
                (Op::Enable, a.clone()),
                (Op::Subscribe, b.clone()),
                (Op::Enable, b.clone())
            ]
        );
        // The enable went through: its failures count as new again.
        r.done(Op::Enable);
        assert_eq!(r.logged, [(Op::Subscribe, b.clone())]);
        r.note(Op::Enable, a.clone());
        assert_eq!(r.logged.len(), 2);
    }

    #[test]
    fn probe_without_bluez_stops_being_present_after_the_bridge() {
        let (mut r, t) = (SiriRemote::probe(), Instant::now());
        assert!(r.seen(true, t));
        // BlueZ gone (GetManagedObjects fails): counted as disconnected.
        assert!(r.seen(false, t + Duration::from_secs(1)));
        assert!(r.seen(false, t + Duration::from_secs(30)));
        assert!(!r.seen(false, t + Duration::from_secs(32)));
    }

    #[test]
    fn only_a_broken_connection_drops_the_bus() {
        let io = std::io::Error::new(std::io::ErrorKind::BrokenPipe, "gone");
        assert!(bus_broken(&zbus::Error::InputOutput(Arc::new(io))));
        // bluetoothd not running: an error reply on a working connection.
        let call = zbus::Message::method_call("/", "GetManagedObjects")
            .unwrap()
            .build(&())
            .unwrap();
        let reply =
            zbus::Message::error(&call.header(), "org.freedesktop.DBus.Error.ServiceUnknown")
                .unwrap()
                .build(&())
                .unwrap();
        assert!(!bus_broken(&zbus::Error::from(reply)));
        assert!(!bus_broken(&zbus::Error::FDO(Box::new(
            zbus::fdo::Error::NameHasNoOwner("org.bluez".into())
        ))));
    }

    #[test]
    fn removing_or_unpairing_the_remote_ends_the_watch() {
        let ifaces = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(removed(DEV, DEV, &ifaces(&[PROPERTIES, DEVICE])));
        assert!(!removed(DEV, DEV, &ifaces(&[BATTERY])));
        assert!(!removed(DEV, "/org/bluez/hci0/dev_11", &ifaces(&[DEVICE])));
        assert!(!removed(
            DEV,
            &format!("{DEV}/service0034"),
            &ifaces(&[DEVICE])
        ));
        let change = |k: &str, b: bool| HashMap::from([(k.to_owned(), v(Value::from(b)))]);
        assert!(unpaired(&change("Paired", false)));
        assert!(!unpaired(&change("Paired", true)));
        assert!(!unpaired(&change("Connected", false)));
    }

    #[test]
    fn battery_added_to_the_remote_is_read_from_interfaces_added() {
        let with = |iface: &str, props: &[(&str, Value<'static>)]| {
            HashMap::from([(
                iface.to_owned(),
                props
                    .iter()
                    .map(|(k, x)| (k.to_string(), v(x.clone())))
                    .collect::<HashMap<_, _>>(),
            )])
        };
        let battery = with(BATTERY, &[("Percentage", Value::U8(88))]);
        assert_eq!(added_battery(DEV, DEV, &battery), Some(88));
        assert_eq!(added_battery(DEV, "/org/bluez/hci0/dev_11", &battery), None);
        assert_eq!(
            added_battery(DEV, DEV, &with(DEVICE, &[("Connected", Value::Bool(true))])),
            None
        );
        assert_eq!(added_battery(DEV, DEV, &with(BATTERY, &[])), None);
    }

    #[test]
    fn connected_means_following_a_remote_not_its_link() {
        // A link that is up, in a driver that is not open: not connected.
        let (mut r, t) = (SiriRemote::probe(), Instant::now());
        r.seen(true, t);
        let mut s = Status::default();
        r.fill_status(&mut s);
        assert!(!s.connected);
    }

    #[test]
    fn no_access_says_how_to_get_the_rule_in_one_line() {
        assert_eq!(
            NO_ACCESS,
            "cannot enable the Apple TV Siri Remote: no access to its hidraw node (update or reinstall \
             agentally — install.sh users: re-run ./install.sh — then reconnect the remote)"
        );
    }

    #[test]
    fn feed_asks_for_nothing_after_a_connect_and_disconnect_in_one_batch() {
        let path = OwnedObjectPath::try_from(format!("{DEV}/service0034/char0039")).unwrap();
        let (mut link, mut buttons, t) = (Link::default(), None, Instant::now());
        let mut out = Vec::new();
        let batch = vec![
            Watch::Buttons(Some(path.clone())),
            Watch::Link(LinkEvent::Connected(true)),
            Watch::Link(LinkEvent::Connected(false)),
        ];
        assert!(feed(&mut link, batch, &mut buttons, t, &mut out).is_empty());
        assert_eq!(buttons, Some(path));
        assert!(out.is_empty());
        let batch = vec![Watch::Link(LinkEvent::Connected(true))];
        assert_eq!(
            feed(&mut link, batch, &mut buttons, t, &mut out),
            [LinkAction::Enable, LinkAction::Subscribe]
        );
    }

    fn v(x: Value<'static>) -> OwnedValue {
        OwnedValue::try_from(x).unwrap()
    }

    /// Adds one object with one interface and its properties.
    fn add(o: &mut ManagedObjects, path: &str, iface: &str, props: Vec<(&str, OwnedValue)>) {
        o.entry(OwnedObjectPath::try_from(path).unwrap())
            .or_default()
            .insert(
                OwnedInterfaceName::try_from(iface).unwrap(),
                props.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
            );
    }

    const DEV: &str = "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF";

    fn remote(o: &mut ManagedObjects, path: &str, modalias: &str, paired: bool, connected: bool) {
        add(
            o,
            path,
            DEVICE,
            vec![
                ("Modalias", v(Value::from(modalias.to_owned()))),
                ("Paired", v(Value::from(paired))),
                ("Connected", v(Value::from(connected))),
                ("ServicesResolved", v(Value::from(connected))),
            ],
        );
    }

    #[test]
    fn paired_remotes_lists_each_with_its_adapter() {
        let mut o = ManagedObjects::new();
        remote(&mut o, DEV, "bluetooth:v004Cp0314d0001", true, false);
        remote(
            &mut o,
            "/org/bluez/hci0/dev_01",
            "bluetooth:v004Cp0314d0001",
            false,
            false,
        );
        remote(
            &mut o,
            "/org/bluez/hci1/dev_02",
            "bluetooth:v004Cp0314d0001",
            true,
            false,
        );
        let path = |p: &str| OwnedObjectPath::try_from(p).unwrap();
        assert_eq!(
            paired_remotes(&o),
            [
                (path("/org/bluez/hci0"), path(DEV)),
                (path("/org/bluez/hci1"), path("/org/bluez/hci1/dev_02")),
            ]
        );
    }

    #[test]
    fn no_bluez_answer_is_not_unpaired() {
        assert!(!unpaired_answer(
            &Err(zbus::Error::Failure("x".into())),
            None
        ));
        assert!(!unpaired_answer(
            &Err(zbus::Error::Failure("x".into())),
            Some("/org/bluez/hci0")
        ));
    }

    #[test]
    fn bluez_without_a_paired_remote_is_unpaired() {
        let mut o = ManagedObjects::new();
        assert!(
            !unpaired_answer(&Ok(o.clone()), None),
            "no adapter: no answer"
        );
        add(&mut o, "/org/bluez/hci0", "org.bluez.Adapter1", vec![]);
        // Never seen a remote: any adapter counts.
        assert!(unpaired_answer(&Ok(o.clone()), None));
        // The adapter it was last found under, there and without a remote.
        assert!(unpaired_answer(&Ok(o.clone()), Some("/org/bluez/hci0")));
        remote(&mut o, DEV, "bluetooth:v004Cp0314d0001", true, false);
        assert!(!unpaired_answer(&Ok(o.clone()), None));
        assert!(!unpaired_answer(&Ok(o), Some("/org/bluez/hci0")));
    }

    #[test]
    fn another_adapter_does_not_stand_in_for_the_remotes_own() {
        // The dongle the remote was paired on (hci1) is unplugged; the
        // built-in adapter (hci0) is still there, without a remote.
        let mut o = ManagedObjects::new();
        add(&mut o, "/org/bluez/hci0", "org.bluez.Adapter1", vec![]);
        assert!(!unpaired_answer(&Ok(o.clone()), Some("/org/bluez/hci1")));
        // Plugged back in, it lists no remote: unpaired.
        add(&mut o, "/org/bluez/hci1", "org.bluez.Adapter1", vec![]);
        assert!(unpaired_answer(&Ok(o), Some("/org/bluez/hci1")));
    }

    #[test]
    fn the_adapter_is_the_devices_parent() {
        assert_eq!(
            adapter_of(&OwnedObjectPath::try_from(DEV).unwrap()).as_deref(),
            Some("/org/bluez/hci0")
        );
    }

    #[test]
    fn find_remote_needs_paired_and_the_modalias() {
        let mut o = ManagedObjects::new();
        assert_eq!(find_remote(&o), None);
        remote(
            &mut o,
            "/org/bluez/hci0/dev_01",
            "bluetooth:v004Cp0314d0001",
            false,
            true,
        );
        remote(
            &mut o,
            "/org/bluez/hci0/dev_02",
            "bluetooth:v004Cp0315d0001",
            true,
            true,
        );
        assert_eq!(find_remote(&o), None);
        remote(&mut o, DEV, "bluetooth:v004Cp0314d0001", true, false);
        add(
            &mut o,
            DEV,
            BATTERY,
            vec![("Percentage", v(Value::from(82u8)))],
        );
        assert_eq!(
            find_remote(&o),
            Some(Remote {
                path: OwnedObjectPath::try_from(DEV).unwrap(),
                connected: false,
                usable: false,
                battery: Some(82),
            })
        );
    }

    #[test]
    fn find_remote_prefers_a_connected_one() {
        let mut o = ManagedObjects::new();
        remote(
            &mut o,
            "/org/bluez/hci0/dev_01",
            "bluetooth:v004Cp0314d0001",
            true,
            false,
        );
        remote(
            &mut o,
            "/org/bluez/hci0/dev_02",
            "bluetooth:v004Cp0314d0001",
            true,
            true,
        );
        let r = find_remote(&o).unwrap();
        assert_eq!(r.path.as_str(), "/org/bluez/hci0/dev_02");
        assert!(r.connected && r.usable);
    }

    #[test]
    fn report_descriptors_lists_report_references_of_the_device() {
        let mut o = ManagedObjects::new();
        remote(&mut o, DEV, "bluetooth:v004Cp0314d0001", true, true);
        let char = |n: &str| format!("{DEV}/service0034/char{n}");
        let uuid = |u: &str| vec![("UUID", v(Value::from(u.to_owned())))];
        add(&mut o, &char("0035"), CHARACTERISTIC, uuid(REPORT_UUID));
        add(&mut o, &char("0039"), CHARACTERISTIC, uuid(REPORT_UUID));
        // Battery Level, not a report.
        add(
            &mut o,
            &char("0060"),
            CHARACTERISTIC,
            uuid("00002a19-0000-1000-8000-00805f9b34fb"),
        );
        let mut cached = uuid(REPORT_REFERENCE_UUID);
        cached.push(("Value", v(Value::from(vec![0xFBu8, 0x01]))));
        add(
            &mut o,
            &format!("{}/desc003b", char("0039")),
            DESCRIPTOR,
            cached,
        );
        add(
            &mut o,
            &format!("{}/desc0037", char("0035")),
            DESCRIPTOR,
            uuid(REPORT_REFERENCE_UUID),
        );
        // Client configuration, not a report reference.
        add(
            &mut o,
            &format!("{}/desc003a", char("0039")),
            DESCRIPTOR,
            uuid("00002902-0000-1000-8000-00805f9b34fb"),
        );
        add(
            &mut o,
            &format!("{}/desc0061", char("0060")),
            DESCRIPTOR,
            uuid(REPORT_REFERENCE_UUID),
        );
        // Another device's report.
        let other = "/org/bluez/hci0/dev_11/service0010/char0011";
        add(&mut o, other, CHARACTERISTIC, uuid(REPORT_UUID));
        add(
            &mut o,
            &format!("{other}/desc0012"),
            DESCRIPTOR,
            uuid(REPORT_REFERENCE_UUID),
        );

        let got: Vec<(String, String, Option<Vec<u8>>)> = report_descriptors(&o, DEV)
            .into_iter()
            .map(|(c, d, val)| (c.to_string(), d.to_string(), val))
            .collect();
        assert_eq!(
            got,
            [
                (char("0035"), format!("{}/desc0037", char("0035")), None),
                (
                    char("0039"),
                    format!("{}/desc003b", char("0039")),
                    Some(vec![0xFB, 0x01])
                ),
            ]
        );
    }
}
