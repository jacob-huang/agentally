//! Pairing the Siri Remote through BlueZ: a Just Works agent, LE discovery
//! for its pairing-mode advertisement, then pair, trust and connect.
//!
//! GNOME's agent fails to pair it (`AuthenticationFailed`), and desktop
//! Bluetooth settings hide it (it advertises with no name), so this does
//! what `bluetoothctl` does with `agent NoInputNoOutput`. Every call skips
//! D-Bus activation: a stopped bluetoothd stays stopped.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use agentally_api::devices::SIRI_REMOTE;
use zbus::blocking::{fdo::DBusProxy, Connection, MessageIterator, Proxy};
use zbus::fdo::ManagedObjects;
use zbus::message::Type;
use zbus::proxy::{CacheProperties, MethodFlags};
use zbus::zvariant::{DynamicDeserialize, DynamicType, ObjectPath, OwnedValue, Value};
use zbus::MatchRule;

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const AGENT_MANAGER: &str = "org.bluez.AgentManager1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";
/// The Siri Remote (A2540) once bonded; agentallyd has the same.
const MODALIAS: &str = "bluetooth:v004Cp0314";
const AGENT_PATH: &str = "/io/github/jacob_huang/agentally/pair_agent";

/// Apple's Bluetooth company id.
const APPLE: u16 = 0x004C;
/// Weaker than this, the advertisement is someone else's remote.
const MIN_RSSI: i16 = -65;

/// Whether an advertisement is a Siri Remote in pairing mode, close by:
/// Apple manufacturer data `07 0d 02 14 03 …` (another byte 2 is a remote that still
/// remembers another host and refuses to pair) (BlueZ strips the company id)
/// at RSSI −65 dBm or stronger.
pub fn pairing_advert(company: u16, data: &[u8], rssi: i16) -> bool {
    company == APPLE && rssi >= MIN_RSSI && pairing_mode(data)
}

/// Apple data of a Siri Remote in pairing mode (`07 0d 02 14 03 …`).
fn pairing_mode(data: &[u8]) -> bool {
    matches!(data, [0x07, 0x0d, 0x02, 0x14, 0x03, ..])
}

/// The identity address in a pairing-mode advertisement
/// (`07 0d 02 14 03 02 <6 bytes> …`), as BlueZ writes addresses
/// ("AA:BB:CC:DD:EE:FF"): the address the remote has once paired, where the
/// advertisement itself comes from a random one.
pub fn advert_identity(data: &[u8]) -> Option<String> {
    if !pairing_mode(data) {
        return None;
    }
    match data.get(5..12)? {
        [0x02, address @ ..] => Some(
            address
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join(":"),
        ),
        _ => None,
    }
}

/// Whether an advertised identity is not the paired remote's.
fn is_other(identity: &str, paired: &str) -> bool {
    !identity.eq_ignore_ascii_case(paired)
}

/// Whether an advertisement is a Siri Remote close by that is not in pairing
/// mode: the same type as [`pairing_advert`] with another byte 2 (it still
/// remembers another host).
fn nearby_unpairable_advert(company: u16, data: &[u8], rssi: i16) -> bool {
    company == APPLE
        && rssi >= MIN_RSSI
        && matches!(data, [0x07, 0x0d, b, 0x14, 0x03, ..] if *b != 0x02)
}

/// The error when no pairing-mode advertisement came within `secs`.
fn timeout_message(secs: u64, seen_not_pairable: bool) -> String {
    let name = SIRI_REMOTE.name;
    if seen_not_pairable {
        format!(
            "an {name} is nearby but not in pairing mode (it may still remember another \
             computer or Apple TV). Hold Back (‹) + Volume Up for about 5 seconds, close to the \
             computer, and run this again"
        )
    } else {
        format!(
            "no {name} in pairing mode came close enough within {secs} s; hold Back (‹) + \
             Volume Up for about 5 seconds, close to the computer, and run this again"
        )
    }
}

/// `Device1.ManufacturerData` (`a{qv}`, each value `ay`) as (company, bytes).
fn manufacturer_data(v: &Value) -> Vec<(u16, Vec<u8>)> {
    let Value::Dict(d) = v else {
        return Vec::new();
    };
    d.iter()
        .filter_map(|(k, v)| {
            let Value::U16(company) = k else {
                return None;
            };
            let v = match v {
                Value::Value(inner) => inner,
                v => v,
            };
            let Value::Array(a) = v else {
                return None;
            };
            let data = a
                .iter()
                .map(|b| u8::try_from(b).ok())
                .collect::<Option<_>>()?;
            Some((*company, data))
        })
        .collect()
}

/// What discovery has shown of one device so far.
#[derive(Debug, Default)]
struct Advert {
    data: Vec<(u16, Vec<u8>)>,
    rssi: Option<i16>,
}

impl Advert {
    fn update(&mut self, props: &HashMap<String, OwnedValue>) {
        if let Some(v) = props.get("ManufacturerData") {
            self.data = manufacturer_data(v);
        }
        if let Some(Value::I16(r)) = props.get("RSSI").map(|v| &**v) {
            self.rssi = Some(*r);
        }
    }

    fn is_nearby_unpairable(&self) -> bool {
        self.rssi.is_some_and(|r| {
            self.data
                .iter()
                .any(|(c, d)| nearby_unpairable_advert(*c, d, r))
        })
    }

    fn is_remote(&self) -> bool {
        self.rssi
            .is_some_and(|r| self.data.iter().any(|(c, d)| pairing_advert(*c, d, r)))
    }

    /// The identity of a remote in pairing mode, close by.
    fn identity(&self) -> Option<String> {
        let r = self.rssi?;
        self.data
            .iter()
            .filter(|(c, d)| pairing_advert(*c, d, r))
            .find_map(|(_, d)| advert_identity(d))
    }

    /// A remote in pairing mode, close by, that is not the one at `paired`.
    fn is_other_remote(&self, paired: &str) -> bool {
        self.identity().is_some_and(|i| is_other(&i, paired))
    }

    /// A remote to pair: in pairing mode, close by, and with `identity` if
    /// given (the remote chosen before a replace).
    fn is_pairable(&self, identity: Option<&str>) -> bool {
        match identity {
            None => self.is_remote(),
            Some(want) => self.identity().is_some_and(|i| !is_other(&i, want)),
        }
    }
}

/// The Bluetooth agent for pairing: NoInputNoOutput, so BlueZ pairs with
/// Just Works; it accepts every request (it is registered only while
/// setup pairs).
struct Agent;

#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {}
    fn request_pin_code(&self, _device: ObjectPath<'_>) -> String {
        "0000".into()
    }
    fn display_pin_code(&self, _device: ObjectPath<'_>, _pincode: &str) {}
    fn request_passkey(&self, _device: ObjectPath<'_>) -> u32 {
        0
    }
    fn display_passkey(&self, _device: ObjectPath<'_>, _passkey: u32, _entered: u16) {}
    fn request_confirmation(&self, _device: ObjectPath<'_>, _passkey: u32) {}
    fn request_authorization(&self, _device: ObjectPath<'_>) {}
    fn authorize_service(&self, _device: ObjectPath<'_>, _uuid: &str) {}
    fn cancel(&self) {}
}

fn agent_path() -> ObjectPath<'static> {
    ObjectPath::from_static_str_unchecked(AGENT_PATH)
}

/// The agent, registered with BlueZ until dropped.
struct Registered<'a>(&'a Connection);

impl<'a> Registered<'a> {
    fn new(bus: &'a Connection) -> Result<Registered<'a>, String> {
        bus.object_server()
            .at(AGENT_PATH, Agent)
            .map_err(|e| e.to_string())?;
        call::<_, ()>(
            bus,
            "/org/bluez",
            AGENT_MANAGER,
            "RegisterAgent",
            &(agent_path(), "NoInputNoOutput"),
        )?;
        let r = Registered(bus);
        call::<_, ()>(
            bus,
            "/org/bluez",
            AGENT_MANAGER,
            "RequestDefaultAgent",
            &(agent_path(),),
        )?;
        Ok(r)
    }
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        let _ = call::<_, ()>(
            self.0,
            "/org/bluez",
            AGENT_MANAGER,
            "UnregisterAgent",
            &(agent_path(),),
        );
        let _ = self.0.object_server().remove::<Agent, _>(AGENT_PATH);
    }
}

/// LE discovery on the adapter, stopped when dropped.
struct Discovery<'a> {
    bus: &'a Connection,
    adapter: &'a str,
    on: bool,
}

impl Discovery<'_> {
    fn start(&mut self) -> Result<(), String> {
        let filter: HashMap<&str, Value> = HashMap::from([("Transport", Value::from("le"))]);
        call::<_, ()>(
            self.bus,
            self.adapter,
            ADAPTER,
            "SetDiscoveryFilter",
            &(filter,),
        )?;
        call::<_, ()>(self.bus, self.adapter, ADAPTER, "StartDiscovery", &())?;
        self.on = true;
        Ok(())
    }

    fn stop(&mut self) {
        if std::mem::take(&mut self.on) {
            let _ = call::<_, ()>(self.bus, self.adapter, ADAPTER, "StopDiscovery", &());
        }
    }
}

impl Drop for Discovery<'_> {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Calls a BlueZ method without D-Bus activation.
fn call<B, R>(
    bus: &Connection,
    path: &str,
    iface: &str,
    method: &str,
    body: &B,
) -> Result<R, String>
where
    B: zbus::export::serde::Serialize + DynamicType,
    R: for<'d> DynamicDeserialize<'d>,
{
    let proxy: Proxy = zbus::blocking::proxy::Builder::new(bus)
        .destination(BLUEZ)
        .and_then(|b| b.path(path))
        .and_then(|b| b.interface(iface))
        .map_err(error)?
        .cache_properties(CacheProperties::No)
        .build()
        .map_err(error)?;
    proxy
        .call_with_flags(method, MethodFlags::NoAutoStart.into(), body)
        .map_err(error)?
        .ok_or_else(|| format!("{method}: no reply"))
}

/// A D-Bus error in words.
fn error(e: zbus::Error) -> String {
    match &e {
        zbus::Error::MethodError(name, _, _)
            if name.as_str() == "org.freedesktop.DBus.Error.ServiceUnknown" =>
        {
            "Bluetooth is not running (bluetoothd is stopped); start it, then run this again".into()
        }
        zbus::Error::MethodError(name, detail, _) => format!(
            "{}{}",
            name.as_str().trim_start_matches("org.bluez.Error."),
            detail
                .as_deref()
                .map(|d| format!(": {d}"))
                .unwrap_or_default()
        ),
        _ => e.to_string(),
    }
}

fn system_bus() -> Result<Connection, String> {
    zbus::blocking::connection::Builder::system()
        .map_err(error)?
        // Pairing takes a few seconds; a silent BlueZ must not hang setup.
        .method_timeout(Duration::from_secs(40))
        .build()
        .map_err(|e| format!("cannot reach the system bus: {e}"))
}

fn managed_objects(bus: &Connection) -> Result<ManagedObjects, String> {
    call(bus, "/", OBJECT_MANAGER, "GetManagedObjects", &())
}

fn props<'a>(
    objects: &'a ManagedObjects,
    path: &str,
    iface: &str,
) -> Option<&'a HashMap<String, OwnedValue>> {
    let (_, ifaces) = objects.iter().find(|(p, _)| p.as_str() == path)?;
    ifaces
        .iter()
        .find(|(i, _)| i.as_str() == iface)
        .map(|(_, p)| p)
}

fn is_paired_remote(objects: &ManagedObjects, path: &str) -> bool {
    let Some(p) = props(objects, path, DEVICE) else {
        return false;
    };
    matches!(p.get("Paired").map(|v| &**v), Some(Value::Bool(true)))
        && matches!(p.get("Modalias").map(|v| &**v), Some(Value::Str(m)) if m.starts_with(MODALIAS))
}

/// The Siri Remote BlueZ has paired: its address, and its name for people.
#[derive(Debug, PartialEq)]
pub struct PairedRemote {
    pub address: String,
    /// Its Bluetooth name (the serial number), else the address.
    pub name: String,
}

/// The Siri Remote BlueZ has paired already, if any.
pub fn paired() -> Result<Option<PairedRemote>, String> {
    let bus = system_bus()?;
    Ok(paired_remote(&managed_objects(&bus)?))
}

/// The paired remote among BlueZ's objects (`<address>` if BlueZ lists
/// none).
fn paired_remote(objects: &ManagedObjects) -> Option<PairedRemote> {
    let path = objects.keys().find(|p| is_paired_remote(objects, p))?;
    let device = props(objects, path, DEVICE);
    let text = |key: &str| match device?.get(key).map(|v| &**v) {
        Some(Value::Str(a)) => Some(a.to_string()),
        _ => None,
    };
    let address = text("Address").unwrap_or_else(|| "<address>".into());
    let name = remote_name(text("Name").as_deref(), &address);
    Some(PairedRemote { address, name })
}

/// What to call a paired remote: its Bluetooth name, else its address.
fn remote_name(name: Option<&str>, address: &str) -> String {
    match name.map(str::trim) {
        Some(n) if !n.is_empty() => n.to_owned(),
        _ => address.to_owned(),
    }
}

/// The adapter to pair with: a powered one first.
fn adapter(objects: &ManagedObjects) -> Result<String, String> {
    let mut found: Vec<(bool, String)> = objects
        .keys()
        .filter_map(|p| {
            let a = props(objects, p, ADAPTER)?;
            let powered = matches!(a.get("Powered").map(|v| &**v), Some(Value::Bool(true)));
            Some((powered, p.to_string()))
        })
        .collect();
    found.sort_by_key(|(powered, p)| (!powered, p.clone()));
    match found.into_iter().next() {
        Some((true, p)) => Ok(p),
        Some((false, _)) => Err("Bluetooth is off: turn it on, then run this again".into()),
        None => Err("no Bluetooth adapter found".into()),
    }
}

/// One device's advertised properties, from a signal.
type Update = (String, HashMap<String, OwnedValue>);

/// Follows devices appearing and changing, on a thread of its own; it ends
/// at the first message after the receiver is gone.
fn watch(bus: &Connection) -> Result<mpsc::Receiver<Update>, String> {
    let rules = || -> zbus::Result<(MatchRule<'static>, MatchRule<'static>)> {
        let added = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(BLUEZ)?
            .interface(OBJECT_MANAGER)?
            .member("InterfacesAdded")?
            .build();
        let changed = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(BLUEZ)?
            .interface(PROPERTIES)?
            .member("PropertiesChanged")?
            .path_namespace("/org/bluez")?
            .build();
        Ok((added, changed))
    };
    let (added, changed) = rules().map_err(error)?;
    let messages = MessageIterator::from(bus);
    let dbus = DBusProxy::new(bus).map_err(error)?;
    for rule in [added.clone(), changed.clone()] {
        dbus.add_match_rule(rule).map_err(|e| error(e.into()))?;
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for msg in messages {
            let Ok(msg) = msg else { return };
            let update = if added.matches(&msg).unwrap_or(false) {
                msg.body()
                    .deserialize::<(
                        zbus::zvariant::OwnedObjectPath,
                        HashMap<String, HashMap<String, OwnedValue>>,
                    )>()
                    .ok()
                    .and_then(|(path, mut ifaces)| Some((path.to_string(), ifaces.remove(DEVICE)?)))
            } else if changed.matches(&msg).unwrap_or(false) {
                let path = msg.header().path().map(|p| p.to_string());
                msg.body()
                    .deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
                    .ok()
                    .filter(|(iface, _, _)| iface == DEVICE)
                    .and_then(|(_, props, _)| Some((path?, props)))
            } else {
                None
            };
            if let Some(u) = update {
                if tx.send(u).is_err() {
                    return;
                }
            }
        }
    });
    Ok(rx)
}

/// Pair, trust and connect the device at `path`.
fn bond(bus: &Connection, path: &str) -> Result<(), String> {
    match call::<_, ()>(bus, path, DEVICE, "Pair", &()) {
        Ok(()) => {}
        Err(e) if e.starts_with("AlreadyExists") => {}
        Err(e) => return Err(e),
    }
    call::<_, ()>(
        bus,
        path,
        PROPERTIES,
        "Set",
        &(DEVICE, "Trusted", Value::from(true)),
    )?;
    // Paired and trusted is what lasts; the remote also connects on its
    // own at its next press.
    match call::<_, ()>(bus, path, DEVICE, "Connect", &()) {
        Ok(()) => {}
        Err(e) if e.starts_with("AlreadyConnected") => {}
        Err(e) => {
            println!("Paired, but not connected yet ({e}); a press on the remote connects it.")
        }
    }
    Ok(())
}

/// Pairing failures in a row before setup gives up: a remote that is not in
/// pairing mode refuses every attempt.
const MAX_FAILURES: u32 = 3;

#[derive(Default)]
struct Failures(u32);

impl Failures {
    /// Count one failure; whether to stop trying.
    fn failed(&mut self) -> bool {
        self.0 += 1;
        self.0 >= MAX_FAILURES
    }
}

/// Pair a Siri Remote in pairing mode, close by, within `timeout`. One
/// already paired: done at once.
pub fn pair(timeout: Duration) -> Result<(), String> {
    pair_where(timeout, None)
}

/// [`pair`], only the remote with `identity` if given.
fn pair_where(timeout: Duration, identity: Option<&str>) -> Result<(), String> {
    let bus = system_bus()?;
    let deadline = Instant::now() + timeout;
    // Following signals before the first read, so nothing falls in between.
    let adverts_rx = watch(&bus)?;
    let objects = managed_objects(&bus)?;
    if identity.is_none() && objects.keys().any(|p| is_paired_remote(&objects, p)) {
        return Ok(());
    }
    let adapter = adapter(&objects)?;
    let _agent = Registered::new(&bus)?;
    let mut discovery = Discovery {
        bus: &bus,
        adapter: &adapter,
        on: false,
    };
    discovery.start()?;
    let mut adverts: HashMap<String, Advert> = HashMap::new();
    for p in objects.keys() {
        if let Some(d) = props(&objects, p, DEVICE) {
            adverts.entry(p.to_string()).or_default().update(d);
        }
    }
    // Each pairing-mode address is tried once: it changes every ~20 s.
    let mut tried: HashSet<String> = HashSet::new();
    let mut failures = Failures::default();
    let below = format!("{adapter}/");
    loop {
        let found = adverts
            .iter()
            .find(|(p, a)| a.is_pairable(identity) && p.starts_with(&below) && !tried.contains(*p))
            .map(|(p, _)| p.clone());
        if let Some(path) = found {
            tried.insert(path.clone());
            discovery.stop();
            println!("Found it; pairing…");
            match bond(&bus, &path) {
                Ok(()) => return Ok(()),
                Err(e) if failures.failed() => {
                    return Err(format!(
                        "the {} refused to pair ({e}): it is probably not in pairing \
                         mode. Hold Back (‹) + Volume Up for about 5 seconds, close to the computer, \
                         and run this again",
                        SIRI_REMOTE.name
                    ))
                }
                Err(e) if Instant::now() < deadline => {
                    println!("Pairing failed ({e}); trying again.");
                    discovery.start()?;
                }
                Err(e) => return Err(format!("pairing the {} failed: {e}", SIRI_REMOTE.name)),
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        match adverts_rx.recv_timeout(left) {
            Ok((path, props)) => adverts.entry(path).or_default().update(&props),
            Err(RecvTimeoutError::Timeout) => {
                let seen = adverts.values().any(Advert::is_nearby_unpairable);
                return Err(timeout_message(timeout.as_secs(), seen));
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err("lost the connection to BlueZ".into())
            }
        }
    }
}

/// How often [`watch_other`] looks whether it should stop.
const STOP_POLL: Duration = Duration::from_millis(250);

/// Discovery until a Siri Remote in pairing mode, close by, shows up whose
/// identity is not `paired` (the address of the remote BlueZ has paired):
/// that identity. None once `timeout` passes or `stop` is set; discovery
/// ends with it.
pub fn watch_other(
    paired: &str,
    timeout: Duration,
    stop: &AtomicBool,
) -> Result<Option<String>, String> {
    let bus = system_bus()?;
    let deadline = Instant::now() + timeout;
    // Following signals before the first read, so nothing falls in between.
    let adverts_rx = watch(&bus)?;
    let objects = managed_objects(&bus)?;
    let adapter = adapter(&objects)?;
    let mut discovery = Discovery {
        bus: &bus,
        adapter: &adapter,
        on: false,
    };
    discovery.start()?;
    let mut adverts: HashMap<String, Advert> = HashMap::new();
    for p in objects.keys() {
        if let Some(d) = props(&objects, p, DEVICE) {
            adverts.entry(p.to_string()).or_default().update(d);
        }
    }
    let below = format!("{adapter}/");
    loop {
        let found = adverts
            .iter()
            .find(|(p, a)| p.starts_with(&below) && a.is_other_remote(paired))
            .and_then(|(_, a)| a.identity());
        if found.is_some() {
            return Ok(found);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        match adverts_rx.recv_timeout(left.min(STOP_POLL)) {
            Ok((path, props)) => adverts.entry(path).or_default().update(&props),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err("lost the connection to BlueZ".into())
            }
        }
    }
}

/// Unpairs the paired remote, `old_name` (as the question named it), with
/// `RemoveDevice`, then pairs, trusts and connects the remote whose
/// pairing-mode advertisements carry `identity`, found anew: its advertising
/// address changes every ~20 s, so the one seen before the question may be
/// stale.
pub fn replace(old_name: &str, identity: &str) -> Result<(), String> {
    let bus = system_bus()?;
    let objects = managed_objects(&bus)?;
    // One remote per computer: every paired one goes.
    for old in objects.keys().filter(|p| is_paired_remote(&objects, p)) {
        let (adapter, _) = old
            .as_str()
            .rsplit_once('/')
            .ok_or_else(|| format!("{old}: no adapter"))?;
        call::<_, ()>(&bus, adapter, ADAPTER, "RemoveDevice", &(old,))
            .map_err(|e| format!("could not unpair the remote {old_name}: {e}"))?;
    }
    println!("Unpaired the remote {old_name}; looking for the new one again…");
    let timeout = Duration::from_secs(crate::setup_device::PAIR_SECONDS);
    pair_where(timeout, Some(identity)).map_err(|e| replace_failed(old_name, &e))
}

/// What a replace says when the new remote was not paired after the old
/// one was unpaired. `e` (a timeout) may say to run this again already.
fn replace_failed(old_name: &str, e: &str) -> String {
    format!(
        "the remote {old_name} is unpaired already, but the new one was not paired by \
         agentally device setup {}: {e}",
        SIRI_REMOTE.id
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADVERT: [u8; 15] = [
        0x07, 0x0d, 0x02, 0x14, 0x03, 0x02, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x4a, 0x4c, 0x4b,
    ];

    #[test]
    fn a_failed_replace_names_the_old_remote_and_says_again_once() {
        let m = replace_failed("H6XYZ0000001", &timeout_message(60, false));
        assert!(
            m.starts_with("the remote H6XYZ0000001 is unpaired already"),
            "{m}"
        );
        assert!(m.contains("agentally device setup siri_remote"), "{m}");
        assert_eq!(m.matches("again").count(), 1, "{m}");
    }

    #[test]
    fn a_timeout_says_whether_a_remote_was_nearby() {
        let nothing = timeout_message(60, false);
        assert!(nothing.starts_with("no Apple TV Siri Remote in pairing mode came close"));
        assert!(nothing.contains("within 60 s"));
        let nearby = timeout_message(60, true);
        assert!(nearby.starts_with(
            "an Apple TV Siri Remote is nearby but not in pairing mode (it may still remember \
             another computer or Apple TV). Hold Back (‹) + Volume Up for about 5 seconds, close \
             to the computer, and run this again"
        ));
    }

    #[test]
    fn a_nearby_remote_that_refuses_is_told_apart() {
        for other in [0x00, 0x01, 0x03] {
            let mut a = ADVERT;
            a[2] = other;
            assert!(nearby_unpairable_advert(0x004C, &a, -50));
            assert!(!nearby_unpairable_advert(0x004C, &a, -70));
        }
        assert!(!nearby_unpairable_advert(0x004C, &ADVERT, -50));
        assert!(!nearby_unpairable_advert(
            0x0075,
            &[0x07, 0x0d, 0x00, 0x14, 0x03],
            -50
        ));
        let mut airpods = ADVERT;
        airpods[1] = 0x19;
        airpods[2] = 0x00;
        assert!(!nearby_unpairable_advert(0x004C, &airpods, -50));
    }

    #[test]
    fn pairing_advert_needs_the_remote_and_a_strong_signal() {
        assert!(pairing_advert(0x004C, &ADVERT, -50));
        assert!(pairing_advert(0x004C, &ADVERT, -65));
        assert!(!pairing_advert(0x004C, &ADVERT, -70));
        assert!(!pairing_advert(0x0075, &ADVERT, -50));
        // AirPods and other Apple devices.
        let mut airpods = ADVERT;
        airpods[1] = 0x19;
        assert!(!pairing_advert(0x004C, &airpods, -50));
        // Same type, other byte 2: a remote that remembers another host.
        for other in [0x00, 0x01] {
            let mut a = ADVERT;
            a[2] = other;
            assert!(!pairing_advert(0x004C, &a, -50));
        }
        assert!(!pairing_advert(0x004C, &ADVERT[..4], -50));
        assert!(!pairing_advert(0x004C, &[], -50));
    }

    /// A remote in pairing mode, as captured.
    const CAPTURED: [u8; 15] = [
        0x07, 0x0d, 0x02, 0x14, 0x03, 0x02, 0x58, 0x0a, 0xd4, 0xab, 0x52, 0x5b, 0x4a, 0x4c, 0x4b,
    ];

    #[test]
    fn advert_identity_reads_bytes_6_to_11() {
        assert_eq!(
            advert_identity(&CAPTURED).as_deref(),
            Some("58:0A:D4:AB:52:5B")
        );
        let mut other = CAPTURED;
        other[2] = 0x00;
        assert_eq!(advert_identity(&other), None);
        assert_eq!(advert_identity(&CAPTURED[..11]), None);
        assert_eq!(advert_identity(&[]), None);
    }

    #[test]
    fn other_remote_differs_from_the_paired_one() {
        assert!(!is_other("58:0A:D4:AB:52:5B", "58:0A:D4:AB:52:5B"));
        assert!(!is_other("58:0A:D4:AB:52:5B", "58:0a:d4:ab:52:5b"));
        assert!(is_other("58:0A:D4:AB:52:5B", "AA:BB:CC:DD:EE:FF"));
    }

    #[test]
    fn another_remote_needs_pairing_mode_a_strong_signal_and_another_identity() {
        let props =
            |k: &str, v: Value| HashMap::from([(k.to_owned(), OwnedValue::try_from(v).unwrap())]);
        let advert = |data: &[u8], rssi: i16| {
            let mut a = Advert::default();
            a.update(&props(
                "ManufacturerData",
                Value::from(HashMap::from([(0x004Cu16, Value::new(data.to_vec()))])),
            ));
            a.update(&props("RSSI", Value::from(rssi)));
            a
        };
        let paired = "AA:BB:CC:DD:EE:FF";
        assert!(advert(&CAPTURED, -50).is_other_remote(paired));
        // The paired remote itself, in pairing mode again.
        assert!(!advert(&CAPTURED, -50).is_other_remote("58:0a:d4:ab:52:5b"));
        assert!(!advert(&CAPTURED, -70).is_other_remote(paired));
        let mut refuses = CAPTURED;
        refuses[2] = 0x00;
        assert!(!advert(&refuses, -50).is_other_remote(paired));
        assert!(!Advert::default().is_other_remote(paired));
    }

    #[test]
    fn gives_up_after_three_failures_in_a_row() {
        let mut f = Failures::default();
        assert!(!f.failed());
        assert!(!f.failed());
        assert!(f.failed());
        assert!(f.failed());
    }

    #[test]
    fn paired_remote_is_the_paired_remotes() {
        let device = |modalias: &str, paired: bool, address: Option<&str>, name: Option<&str>| {
            let mut p = HashMap::from([
                (
                    "Modalias".to_owned(),
                    OwnedValue::try_from(Value::from(modalias.to_owned())).unwrap(),
                ),
                (
                    "Paired".to_owned(),
                    OwnedValue::try_from(Value::from(paired)).unwrap(),
                ),
            ]);
            for (k, v) in [("Address", address), ("Name", name)] {
                if let Some(v) = v {
                    p.insert(
                        k.to_owned(),
                        OwnedValue::try_from(Value::from(v.to_owned())).unwrap(),
                    );
                }
            }
            HashMap::from([(
                zbus::names::OwnedInterfaceName::try_from(DEVICE).unwrap(),
                p,
            )])
        };
        let path = |p: &str| zbus::zvariant::OwnedObjectPath::try_from(p).unwrap();
        let remote = |address: &str, name: &str| PairedRemote {
            address: address.into(),
            name: name.into(),
        };
        let mut o = ManagedObjects::new();
        o.insert(
            path("/org/bluez/hci0/dev_01"),
            device(
                "bluetooth:v004Cp0314d0001",
                false,
                Some("11:11:11:11:11:11"),
                None,
            ),
        );
        o.insert(
            path("/org/bluez/hci0/dev_02"),
            device(
                "bluetooth:v004Cp0315d0001",
                true,
                Some("22:22:22:22:22:22"),
                None,
            ),
        );
        assert_eq!(paired_remote(&o), None);
        o.insert(
            path("/org/bluez/hci0/dev_03"),
            device(
                "bluetooth:v004Cp0314d0001",
                true,
                Some("AA:BB:CC:DD:EE:FF"),
                Some("H6XYZ0000001"),
            ),
        );
        assert_eq!(
            paired_remote(&o),
            Some(remote("AA:BB:CC:DD:EE:FF", "H6XYZ0000001"))
        );
        o.insert(
            path("/org/bluez/hci0/dev_03"),
            device(
                "bluetooth:v004Cp0314d0001",
                true,
                Some("AA:BB:CC:DD:EE:FF"),
                None,
            ),
        );
        assert_eq!(
            paired_remote(&o),
            Some(remote("AA:BB:CC:DD:EE:FF", "AA:BB:CC:DD:EE:FF"))
        );
        o.insert(
            path("/org/bluez/hci0/dev_03"),
            device("bluetooth:v004Cp0314d0001", true, None, None),
        );
        assert_eq!(paired_remote(&o), Some(remote("<address>", "<address>")));
    }

    #[test]
    fn a_paired_remote_is_named_by_its_name_or_address() {
        assert_eq!(remote_name(Some("H6XYZ0000001"), "AA:BB"), "H6XYZ0000001");
        assert_eq!(remote_name(None, "AA:BB"), "AA:BB");
        assert_eq!(remote_name(Some(" "), "AA:BB"), "AA:BB");
    }

    #[test]
    fn pairing_after_a_replace_takes_only_that_identity() {
        let props =
            |k: &str, v: Value| HashMap::from([(k.to_owned(), OwnedValue::try_from(v).unwrap())]);
        let mut a = Advert::default();
        a.update(&props(
            "ManufacturerData",
            Value::from(HashMap::from([(0x004Cu16, Value::new(CAPTURED.to_vec()))])),
        ));
        a.update(&props("RSSI", Value::from(-50i16)));
        assert!(a.is_pairable(None));
        assert!(a.is_pairable(Some("58:0A:D4:AB:52:5B")));
        assert!(a.is_pairable(Some("58:0a:d4:ab:52:5b")));
        assert!(!a.is_pairable(Some("AA:BB:CC:DD:EE:FF")));
        // Out of reach: neither.
        a.update(&props("RSSI", Value::from(-80i16)));
        assert!(!a.is_pairable(None));
        assert!(!a.is_pairable(Some("58:0A:D4:AB:52:5B")));
    }

    #[test]
    fn manufacturer_data_reads_bluez_a_qv() {
        let map: HashMap<u16, Value> = HashMap::from([(0x004C, Value::new(ADVERT.to_vec()))]);
        let v = Value::from(map);
        assert_eq!(manufacturer_data(&v), [(0x004C, ADVERT.to_vec())]);
        assert!(manufacturer_data(&Value::from(7u32)).is_empty());

        let mut a = Advert::default();
        let props =
            |k: &str, v: Value| HashMap::from([(k.to_owned(), OwnedValue::try_from(v).unwrap())]);
        a.update(&props(
            "ManufacturerData",
            Value::from(HashMap::from([(0x004Cu16, Value::new(ADVERT.to_vec()))])),
        ));
        // Not before its signal strength is known.
        assert!(!a.is_remote());
        a.update(&props("RSSI", Value::from(-55i16)));
        assert!(a.is_remote());
        a.update(&props("RSSI", Value::from(-80i16)));
        assert!(!a.is_remote());
    }
}
