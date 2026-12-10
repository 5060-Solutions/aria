//! Bluetooth proximity on Linux: BlueZ over D-Bus, through `zbus` (pure Rust,
//! so the build needs no libdbus and no libbluetooth headers).
//!
//! Scanning asks the adapter (`org.bluez.Adapter1`) for LE discovery filtered
//! to the contract's service UUID with duplicates on, and reads what BlueZ
//! publishes about each device (`org.bluez.Device1`) through
//! `PropertiesChanged` and `InterfacesAdded`: the UUID list, the service data
//! and the RSSI. BlueZ merges the advertising data and the scan response into
//! those properties, so both forms of the contract arrive the same way.
//!
//! Advertising registers an `org.bluez.LEAdvertisement1` object with
//! `org.bluez.LEAdvertisingManager1`. What BlueZ cannot do, and what that
//! costs (see the PR):
//!
//! - It has no separate scan response property, and the service data section
//!   (2 + 16 + 13 = 31 bytes) fills the legacy packet, so the UUID list the
//!   contract puts beside it cannot go along. The advertisement is a
//!   `broadcast` (not connectable, no flags section, no name) with the service
//!   data alone, as on Windows: an Android or desktop scanner finds the token
//!   by its service data; an iPhone's background scan, which filters on the UUID
//!   list, will not see this computer.
//! - The radio address is the controller's. The advertisement is unregistered
//!   and registered again at every rotation, which is the only lever; controller
//!   privacy (`btmgmt privacy on`) is what makes the address private.
//!
//! The pure parts (what a device update means, which adapter to use, what a
//! D-Bus error means for the person) are tested here; the bus calls are only
//! exercised on a Linux machine with BlueZ.

use super::token::SERVICE_UUID;
use super::{
    Advertisement, Advertiser, BleError, OnAdvertisement, OnProblem, Problem, Scanner, Token,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;
use zbus::{ObjectPath, OwnedObjectPath, OwnedVariant, Variant};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const ADVERTISING_MANAGER: &str = "org.bluez.LEAdvertisingManager1";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";

type Props = HashMap<String, OwnedVariant>;
type Objects = Vec<(String, HashMap<String, Props>)>;

/// What the person can do about a D-Bus error from BlueZ or the bus.
pub fn problem_of_dbus_error(name: &str, message: &str) -> Problem {
    let message = message.to_ascii_lowercase();
    match name {
        // The bus policy refused this user: BlueZ's policy file lets the
        // logged-in seat user (or the `bluetooth` group) talk to it.
        "org.freedesktop.DBus.Error.AccessDenied"
        | "org.freedesktop.DBus.Error.AuthFailed"
        | "org.bluez.Error.NotAuthorized"
        | "org.bluez.Error.NotPermitted" => Problem::Permission,
        // bluetoothd is not running, or there is no bus to ask.
        "org.freedesktop.DBus.Error.ServiceUnknown"
        | "org.freedesktop.DBus.Error.NameHasNoOwner"
        | "org.freedesktop.DBus.Error.NoServer"
        | "org.freedesktop.DBus.Error.FileNotFound"
        | "org.bluez.Error.NotReady"
        | "org.bluez.Error.NotAvailable"
        | "org.bluez.Error.NotSupported" => Problem::NoRadio,
        _ if message.contains("rfkill")
            || message.contains("blocked")
            || message.contains("powered") =>
        {
            Problem::NoRadio
        }
        _ => Problem::Other,
    }
}

fn refused(e: zbus::Error) -> BleError {
    let (problem, why) = match &e {
        zbus::Error::MethodError(name, message, _) => {
            let message = message.as_deref().unwrap_or("");
            (
                problem_of_dbus_error(name.as_str(), message),
                format!("{}: {message}", name.as_str()),
            )
        }
        zbus::Error::InputOutput(_) | zbus::Error::Address(_) | zbus::Error::Connection(..) => {
            (Problem::NoRadio, e.to_string())
        }
        _ => (Problem::Other, e.to_string()),
    };
    log::warn!("[ble] BlueZ refused: {why}");
    BleError::Refused(problem, why)
}

/// One Bluetooth adapter BlueZ knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterInfo {
    pub path: String,
    pub powered: bool,
    /// Whether it offers `LEAdvertisingManager1`.
    pub can_advertise: bool,
}

/// The adapters among BlueZ's managed objects (the reply of `GetManagedObjects`
/// as strings).
pub fn adapters_of(objects: &Objects) -> Vec<AdapterInfo> {
    let mut adapters: Vec<AdapterInfo> = objects
        .iter()
        .filter_map(|(path, interfaces)| {
            let props = interfaces.get(ADAPTER)?;
            let powered = props
                .get("Powered")
                .and_then(|v| bool::try_from(v).ok())
                .unwrap_or(false);
            Some(AdapterInfo {
                path: path.clone(),
                powered,
                can_advertise: interfaces.contains_key(ADVERTISING_MANAGER),
            })
        })
        .collect();
    adapters.sort_by(|a, b| a.path.cmp(&b.path));
    adapters
}

/// The adapter to use: the first one that is switched on (and, to advertise,
/// can). Otherwise the reason there is none.
pub fn pick_adapter(
    adapters: &[AdapterInfo],
    advertising: bool,
) -> Result<&AdapterInfo, (Problem, String)> {
    if adapters.is_empty() {
        return Err((
            Problem::NoRadio,
            "this computer has no Bluetooth adapter".into(),
        ));
    }
    let usable: Vec<&AdapterInfo> = adapters
        .iter()
        .filter(|a| !advertising || a.can_advertise)
        .collect();
    if usable.is_empty() {
        return Err((
            Problem::Other,
            "the Bluetooth adapter cannot advertise".into(),
        ));
    }
    usable.into_iter().find(|a| a.powered).ok_or((
        Problem::NoRadio,
        "the Bluetooth adapter is switched off".into(),
    ))
}

/// What one `Device1` property change says. A field is `Some` only when the
/// change carried it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DeviceUpdate {
    pub service_uuids: Option<Vec<Uuid>>,
    pub service_data: Option<Vec<(Uuid, Vec<u8>)>>,
    pub rssi: Option<i16>,
}

impl DeviceUpdate {
    fn is_empty(&self) -> bool {
        self.service_uuids.is_none() && self.service_data.is_none() && self.rssi.is_none()
    }
}

/// Reads the `Device1` properties this scanner cares about. Anything of an
/// unexpected type is skipped, never an error: it is another device's data.
pub fn update_of(props: &Props) -> DeviceUpdate {
    let service_uuids = props.get("UUIDs").and_then(|v| {
        let list = Vec::<String>::try_from(v.try_clone().ok()?).ok()?;
        Some(
            list.iter()
                .filter_map(|s| Uuid::parse_str(s).ok())
                .collect(),
        )
    });
    let service_data = props.get("ServiceData").and_then(|v| {
        let map = HashMap::<String, OwnedVariant>::try_from(v.try_clone().ok()?).ok()?;
        Some(
            map.into_iter()
                .filter_map(|(k, v)| {
                    Some((Uuid::parse_str(&k).ok()?, Vec::<u8>::try_from(v).ok()?))
                })
                .collect(),
        )
    });
    let rssi = props.get("RSSI").and_then(|v| i16::try_from(v).ok());
    DeviceUpdate {
        service_uuids,
        service_data,
        rssi,
    }
}

/// How many devices the merger remembers. Devices with a rotating address
/// come and go, and BlueZ says when one is removed; this bounds the memory if
/// a signal is missed.
const MAX_DEVICES: usize = 1024;

/// BlueZ reports only what changed, so each device's last known advertisement
/// is kept to give every signal the whole picture: an RSSI change alone, which
/// is all a steady beacon sends, still names the token heard before.
#[derive(Default)]
pub struct Merger {
    devices: HashMap<String, Advertisement>,
}

impl Merger {
    /// Remember what BlueZ already knows of a device without calling it a
    /// sighting (its data may be minutes old).
    pub fn prime(&mut self, path: &str, update: DeviceUpdate) {
        self.merge(path, update);
    }

    /// Fold a change in; the advertisement to report, or `None` when the
    /// change carried nothing about the advertisement.
    pub fn apply(&mut self, path: &str, update: DeviceUpdate) -> Option<Advertisement> {
        if update.is_empty() {
            return None;
        }
        Some(self.merge(path, update).clone())
    }

    fn merge(&mut self, path: &str, update: DeviceUpdate) -> &Advertisement {
        if self.devices.len() >= MAX_DEVICES && !self.devices.contains_key(path) {
            self.devices.clear();
        }
        let ad = self.devices.entry(path.to_string()).or_default();
        if let Some(u) = update.service_uuids {
            ad.service_uuids = u;
        }
        if let Some(d) = update.service_data {
            ad.service_data = d;
        }
        if update.rssi.is_some() {
            ad.rssi = update.rssi;
        }
        ad
    }

    pub fn forget(&mut self, path: &str) {
        self.devices.remove(path);
    }
}

/// The service data BlueZ puts on the air: the contract's UUID and the 13-byte
/// payload.
pub fn service_data_of(token: Token) -> (String, Vec<u8>) {
    (SERVICE_UUID.to_string(), token.payload().to_vec())
}

/// `LEAdvertisement1` type of a beacon nobody connects to.
const ADVERTISEMENT_TYPE: &str = "broadcast";

/// The object BlueZ reads the advertisement from.
struct LeAdvertisement {
    token: Token,
    released: Arc<AtomicBool>,
}

#[zbus::interface(name = "org.bluez.LEAdvertisement1")]
impl LeAdvertisement {
    /// BlueZ calls this when it drops the advertisement on its own (the
    /// adapter was switched off, bluetoothd restarted).
    fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
    }

    #[zbus(property, name = "Type")]
    fn kind(&self) -> String {
        ADVERTISEMENT_TYPE.to_string()
    }

    #[zbus(property, name = "ServiceData")]
    fn service_data(&self) -> HashMap<String, Variant<'static>> {
        let (uuid, data) = service_data_of(self.token);
        HashMap::from([(uuid, Variant::from(data))])
    }
}

async fn objects_async(conn: &zbus::Connection) -> Result<Objects, BleError> {
    let proxy = zbus::Proxy::new(conn, BLUEZ, "/", OBJECT_MANAGER)
        .await
        .map_err(refused)?;
    let objects: HashMap<OwnedObjectPath, HashMap<String, Props>> = proxy
        .call("GetManagedObjects", &())
        .await
        .map_err(refused)?;
    Ok(objects
        .into_iter()
        .map(|(p, i)| (p.to_string(), i))
        .collect())
}

fn unusable((problem, why): (Problem, String)) -> BleError {
    BleError::Refused(problem, why)
}

/// The advertiser is driven from plain threads and zbus is async only since
/// 6.0, so its bus calls run in `zbus::block_on`. Between calls zbus's own
/// helper thread keeps the connection going, which is what answers BlueZ when
/// it reads the advertisement or calls `Release`.
struct ActiveAdvertisement {
    conn: zbus::Connection,
    adapter: String,
    path: String,
    released: Arc<AtomicBool>,
}

pub struct BluezAdvertiser {
    active: Mutex<Option<ActiveAdvertisement>>,
    counter: AtomicU32,
}

impl BluezAdvertiser {
    pub fn new() -> Self {
        Self {
            active: Mutex::new(None),
            counter: AtomicU32::new(0),
        }
    }

    fn take_down(active: ActiveAdvertisement) {
        zbus::block_on(async {
            if let Ok(proxy) = zbus::Proxy::new(
                &active.conn,
                BLUEZ,
                active.adapter.as_str(),
                ADVERTISING_MANAGER,
            )
            .await
            {
                if let Ok(path) = ObjectPath::try_from(active.path.as_str()) {
                    let _ = proxy
                        .call::<_, _, ()>("UnregisterAdvertisement", &(path,))
                        .await;
                }
            }
            let _ = active
                .conn
                .object_server()
                .remove::<LeAdvertisement, _>(active.path.as_str())
                .await;
        });
    }
}

impl Advertiser for BluezAdvertiser {
    fn available(&self) -> bool {
        true
    }

    /// A new registration for every token, so the old advertisement is gone
    /// before the new one starts.
    fn start(&self, token: Token) -> Result<(), BleError> {
        let mut slot = self.active.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(old) = slot.take() {
            Self::take_down(old);
        }
        let path = format!(
            "/com/5060solutions/aria/advertisement{}",
            self.counter.fetch_add(1, Ordering::Relaxed)
        );
        let released = Arc::new(AtomicBool::new(false));
        let (conn, adapter) = zbus::block_on(async {
            let conn = zbus::Connection::system().await.map_err(refused)?;
            let adapters = adapters_of(&objects_async(&conn).await?);
            let adapter = pick_adapter(&adapters, true)
                .map_err(unusable)?
                .path
                .clone();
            conn.object_server()
                .at(
                    path.as_str(),
                    LeAdvertisement {
                        token,
                        released: Arc::clone(&released),
                    },
                )
                .await
                .map_err(refused)?;
            let registered = async {
                let proxy =
                    zbus::Proxy::new(&conn, BLUEZ, adapter.as_str(), ADVERTISING_MANAGER).await?;
                let object = ObjectPath::try_from(path.as_str())?;
                proxy
                    .call::<_, _, ()>(
                        "RegisterAdvertisement",
                        &(object, HashMap::<&str, Variant<'_>>::new()),
                    )
                    .await
            }
            .await;
            if let Err(e) = registered {
                let _ = conn
                    .object_server()
                    .remove::<LeAdvertisement, _>(path.as_str())
                    .await;
                return Err(refused(e));
            }
            Ok::<_, BleError>((conn, adapter))
        })?;
        *slot = Some(ActiveAdvertisement {
            conn,
            adapter,
            path,
            released,
        });
        Ok(())
    }

    fn stop(&self) {
        if let Some(active) = self.active.lock().unwrap_or_else(|p| p.into_inner()).take() {
            Self::take_down(active);
        }
    }

    fn failure(&self) -> Option<Problem> {
        let slot = self.active.lock().unwrap_or_else(|p| p.into_inner());
        let active = slot.as_ref()?;
        if !active.released.load(Ordering::SeqCst) {
            return None;
        }
        // BlueZ let go of it: say whether the adapter was switched off.
        let off = zbus::block_on(objects_async(&active.conn))
            .map(|o| pick_adapter(&adapters_of(&o), true).is_err())
            .unwrap_or(true);
        Some(if off {
            Problem::NoRadio
        } else {
            Problem::Other
        })
    }
}

struct ScanRun {
    stop: tokio::sync::oneshot::Sender<()>,
    thread: std::thread::JoinHandle<()>,
}

pub struct BluezScanner {
    run: Mutex<Option<ScanRun>>,
}

impl BluezScanner {
    pub fn new() -> Self {
        Self {
            run: Mutex::new(None),
        }
    }
}

impl Scanner for BluezScanner {
    fn available(&self) -> bool {
        true
    }

    fn start(
        &self,
        on_advertisement: OnAdvertisement,
        on_problem: OnProblem,
    ) -> Result<(), BleError> {
        let mut slot = self.run.lock().unwrap_or_else(|p| p.into_inner());
        if slot.is_some() {
            return Ok(());
        }
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let thread = std::thread::Builder::new()
            .name("ble-bluez-scan".into())
            .spawn(move || {
                match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt.block_on(scan(ready_tx, on_advertisement, on_problem, stop_rx)),
                    Err(e) => {
                        let _ =
                            ready_tx.send(Err(BleError::Refused(Problem::Other, e.to_string())));
                    }
                }
            })
            .map_err(|e| BleError::Refused(Problem::Other, e.to_string()))?;
        match ready_rx.recv() {
            Ok(Ok(())) => {
                *slot = Some(ScanRun {
                    stop: stop_tx,
                    thread,
                });
                Ok(())
            }
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err(BleError::Refused(
                    Problem::Other,
                    "the Bluetooth scan thread ended".into(),
                ))
            }
        }
    }

    fn stop(&self) {
        if let Some(run) = self.run.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let _ = run.stop.send(());
            let _ = run.thread.join();
        }
    }
}

fn filter_options() -> HashMap<&'static str, Variant<'static>> {
    HashMap::from([
        ("UUIDs", Variant::from(vec![SERVICE_UUID.to_string()])),
        ("Transport", Variant::from("le")),
        ("DuplicateData", Variant::from(true)),
    ])
}

/// Tell BlueZ what to look for and start discovery. Another client already
/// discovering is not a failure: the filter is merged and signals still come.
async fn start_discovery(conn: &zbus::Connection, adapter: &str) -> Result<(), BleError> {
    let proxy = zbus::Proxy::new(conn, BLUEZ, adapter, ADAPTER)
        .await
        .map_err(refused)?;
    proxy
        .call::<_, _, ()>("SetDiscoveryFilter", &(filter_options(),))
        .await
        .map_err(refused)?;
    match proxy.call::<_, _, ()>("StartDiscovery", &()).await {
        Ok(()) => Ok(()),
        Err(zbus::Error::MethodError(name, _, _))
            if name.as_str() == "org.bluez.Error.InProgress" =>
        {
            Ok(())
        }
        Err(e) => Err(refused(e)),
    }
}

fn rule(
    interface: &str,
    member: Option<&str>,
    path: Option<&str>,
    arg0: Option<&str>,
) -> zbus::Result<zbus::MatchRule<'static>> {
    let mut builder = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(BLUEZ)
        .interface(interface);
    if let Some(m) = member {
        builder = builder.member(m);
    }
    if let Some(p) = path {
        builder = builder.path(p);
    }
    if let Some(a) = arg0 {
        builder = builder.add_arg(a);
    }
    Ok(builder.build()?.to_owned())
}

async fn stream_for(
    conn: &zbus::Connection,
    rule: zbus::MatchRule<'static>,
) -> Result<zbus::MessageStream, BleError> {
    zbus::MessageStream::for_match_rule(rule, conn, None)
        .await
        .map_err(refused)
}

/// The scan: set up, tell `ready`, then read signals until told to stop.
async fn scan(
    ready: std::sync::mpsc::Sender<Result<(), BleError>>,
    on_advertisement: OnAdvertisement,
    on_problem: OnProblem,
    mut stop: tokio::sync::oneshot::Receiver<()>,
) {
    use futures_util::StreamExt;

    let setup = async {
        let conn = zbus::Connection::system().await.map_err(refused)?;
        let objects = objects_async(&conn).await?;
        let adapters = adapters_of(&objects);
        let adapter = pick_adapter(&adapters, false)
            .map_err(unusable)?
            .path
            .clone();
        let rules = (|| {
            Ok::<_, zbus::Error>((
                rule(
                    "org.freedesktop.DBus.Properties",
                    Some("PropertiesChanged"),
                    None,
                    Some(DEVICE),
                )?,
                rule(OBJECT_MANAGER, None, None, None)?,
                rule(
                    "org.freedesktop.DBus.Properties",
                    Some("PropertiesChanged"),
                    Some(&adapter),
                    Some(ADAPTER),
                )?,
            ))
        })()
        .map_err(refused)?;
        // Streams first, so nothing between starting discovery and reading is lost.
        let devices = stream_for(&conn, rules.0).await?;
        let objects_signals = stream_for(&conn, rules.1).await?;
        let adapter_signals = stream_for(&conn, rules.2).await?;
        let mut merger = Merger::default();
        for (path, interfaces) in &objects {
            if let Some(props) = interfaces.get(DEVICE) {
                merger.prime(path, update_of(props));
            }
        }
        start_discovery(&conn, &adapter).await?;
        Ok::<_, BleError>((
            conn,
            adapter,
            devices,
            objects_signals,
            adapter_signals,
            merger,
        ))
    };
    let (conn, adapter, mut devices, mut objects_signals, mut adapter_signals, mut merger) =
        match setup.await {
            Ok(s) => s,
            Err(e) => {
                let _ = ready.send(Err(e));
                return;
            }
        };
    let _ = ready.send(Ok(()));

    loop {
        tokio::select! {
            _ = &mut stop => break,
            Some(Ok(msg)) = devices.next() => {
                let header = msg.header();
                let Some(path) = header.path().map(|p| p.to_string()) else { continue };
                let Ok((_, changed, _)) = msg.body().deserialize::<(String, Props, Vec<String>)>() else { continue };
                if let Some(ad) = merger.apply(&path, update_of(&changed)) {
                    on_advertisement(ad);
                }
            }
            Some(Ok(msg)) = objects_signals.next() => {
                let header = msg.header();
                match header.member().map(|m| m.as_str()) {
                    Some("InterfacesAdded") => {
                        let Ok((path, interfaces)) =
                            msg.body().deserialize::<(OwnedObjectPath, HashMap<String, Props>)>()
                        else { continue };
                        if let Some(props) = interfaces.get(DEVICE) {
                            if let Some(ad) = merger.apply(path.as_str(), update_of(props)) {
                                on_advertisement(ad);
                            }
                        }
                    }
                    Some("InterfacesRemoved") => {
                        if let Ok((path, _)) =
                            msg.body().deserialize::<(OwnedObjectPath, Vec<String>)>()
                        {
                            merger.forget(path.as_str());
                        }
                    }
                    _ => {}
                }
            }
            Some(Ok(msg)) = adapter_signals.next() => {
                let Ok((_, changed, _)) = msg.body().deserialize::<(String, Props, Vec<String>)>() else { continue };
                match changed.get("Powered").and_then(|v| bool::try_from(v).ok()) {
                    Some(false) => on_problem(Some(Problem::NoRadio)),
                    Some(true) => {
                        // Switching the adapter off ends discovery; start it again.
                        match start_discovery(&conn, &adapter).await {
                            Ok(()) => on_problem(None),
                            Err(BleError::Refused(p, _)) => on_problem(Some(p)),
                            Err(BleError::Unavailable) => on_problem(Some(Problem::Other)),
                        }
                    }
                    None => {}
                }
            }
            else => {
                // The bus connection ended under us.
                on_problem(Some(Problem::Other));
                break;
            }
        }
    }
    if let Ok(proxy) = zbus::Proxy::new(&conn, BLUEZ, adapter.as_str(), ADAPTER).await {
        let _ = proxy.call::<_, _, ()>("StopDiscovery", &()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value<T: Into<Variant<'static>>>(v: T) -> OwnedVariant {
        OwnedVariant::try_from(v.into()).unwrap()
    }

    fn token() -> Token {
        Token::from_hex("00112233445566778899aabb").unwrap()
    }

    fn adapter(path: &str, powered: bool, can_advertise: bool) -> AdapterInfo {
        AdapterInfo {
            path: path.into(),
            powered,
            can_advertise,
        }
    }

    #[test]
    fn the_first_powered_adapter_is_used() {
        let list = [
            adapter("/org/bluez/hci0", false, true),
            adapter("/org/bluez/hci1", true, true),
        ];
        assert_eq!(pick_adapter(&list, false).unwrap().path, "/org/bluez/hci1");
    }

    #[test]
    fn no_adapter_and_a_switched_off_adapter_are_a_missing_radio() {
        assert_eq!(pick_adapter(&[], false).unwrap_err().0, Problem::NoRadio);
        let off = [adapter("/org/bluez/hci0", false, true)];
        assert_eq!(pick_adapter(&off, false).unwrap_err().0, Problem::NoRadio);
    }

    #[test]
    fn advertising_needs_an_adapter_that_can() {
        let list = [
            adapter("/org/bluez/hci0", true, false),
            adapter("/org/bluez/hci1", true, true),
        ];
        assert_eq!(pick_adapter(&list, true).unwrap().path, "/org/bluez/hci1");
        assert_eq!(pick_adapter(&list, false).unwrap().path, "/org/bluez/hci0");
        let only = [adapter("/org/bluez/hci0", true, false)];
        assert_eq!(pick_adapter(&only, true).unwrap_err().0, Problem::Other);
    }

    #[test]
    fn adapters_are_read_from_the_managed_objects() {
        let mut hci0: HashMap<String, Props> = HashMap::new();
        hci0.insert(
            ADAPTER.into(),
            HashMap::from([("Powered".to_string(), value(true))]),
        );
        hci0.insert(ADVERTISING_MANAGER.into(), HashMap::new());
        let mut device: HashMap<String, Props> = HashMap::new();
        device.insert(DEVICE.into(), HashMap::new());
        let objects: Objects = vec![
            ("/org/bluez/hci0/dev_AA".into(), device),
            ("/org/bluez/hci0".into(), hci0),
        ];
        assert_eq!(
            adapters_of(&objects),
            vec![adapter("/org/bluez/hci0", true, true)]
        );
    }

    #[test]
    fn dbus_errors_map_to_what_the_person_can_do() {
        let p = problem_of_dbus_error;
        assert_eq!(
            p("org.freedesktop.DBus.Error.AccessDenied", ""),
            Problem::Permission
        );
        assert_eq!(p("org.bluez.Error.NotAuthorized", ""), Problem::Permission);
        assert_eq!(
            p("org.freedesktop.DBus.Error.ServiceUnknown", ""),
            Problem::NoRadio
        );
        assert_eq!(
            p("org.bluez.Error.NotReady", "Resource Not Ready"),
            Problem::NoRadio
        );
        assert_eq!(
            p("org.bluez.Error.Failed", "Blocked through rfkill"),
            Problem::NoRadio
        );
        assert_eq!(
            p("org.bluez.Error.Failed", "something else"),
            Problem::Other
        );
        assert_eq!(
            p("org.bluez.Error.InvalidLength", "Advertisement too long"),
            Problem::Other
        );
    }

    #[test]
    fn a_device_update_reads_uuids_service_data_and_rssi() {
        let token = token();
        let mut props: Props = HashMap::new();
        props.insert(
            "UUIDs".into(),
            value(vec![SERVICE_UUID.to_string(), "not a uuid".to_string()]),
        );
        props.insert(
            "ServiceData".into(),
            value(HashMap::from([(
                SERVICE_UUID.to_string(),
                Variant::from(token.payload().to_vec()),
            )])),
        );
        props.insert("RSSI".into(), value(-63i16));
        let u = update_of(&props);
        assert_eq!(u.service_uuids, Some(vec![SERVICE_UUID]));
        assert_eq!(
            u.service_data,
            Some(vec![(SERVICE_UUID, token.payload().to_vec())])
        );
        assert_eq!(u.rssi, Some(-63));
    }

    #[test]
    fn properties_of_an_unexpected_type_are_skipped() {
        let mut props: Props = HashMap::new();
        props.insert("RSSI".into(), value("loud"));
        props.insert("UUIDs".into(), value(7u32));
        assert_eq!(update_of(&props), DeviceUpdate::default());
    }

    #[test]
    fn a_steady_beacon_is_heard_again_on_every_rssi_change() {
        let mut merger = Merger::default();
        let first = merger
            .apply(
                "/dev_A",
                DeviceUpdate {
                    service_data: Some(vec![(SERVICE_UUID, token().payload().to_vec())]),
                    rssi: Some(-70),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(first.token(), Some(token()));
        // Only the signal strength changed: the token is still the one heard.
        let again = merger
            .apply(
                "/dev_A",
                DeviceUpdate {
                    rssi: Some(-55),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(again.token(), Some(token()));
        assert_eq!(again.rssi, Some(-55));
    }

    #[test]
    fn what_bluez_knew_before_the_scan_is_not_a_sighting_until_the_device_is_heard() {
        let mut merger = Merger::default();
        merger.prime(
            "/dev_A",
            DeviceUpdate {
                service_data: Some(vec![(SERVICE_UUID, token().payload().to_vec())]),
                ..Default::default()
            },
        );
        assert_eq!(merger.apply("/dev_A", DeviceUpdate::default()), None);
        let heard = merger
            .apply(
                "/dev_A",
                DeviceUpdate {
                    rssi: Some(-60),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(heard.token(), Some(token()));
    }

    #[test]
    fn a_rotated_token_replaces_the_old_one_and_a_removed_device_is_forgotten() {
        let mut merger = Merger::default();
        let other = Token::from_hex("ffffffffffffffffffffffff").unwrap();
        merger.apply(
            "/dev_A",
            DeviceUpdate {
                service_data: Some(vec![(SERVICE_UUID, token().payload().to_vec())]),
                ..Default::default()
            },
        );
        let ad = merger
            .apply(
                "/dev_A",
                DeviceUpdate {
                    service_data: Some(vec![(SERVICE_UUID, other.payload().to_vec())]),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(ad.token(), Some(other));
        merger.forget("/dev_A");
        let after = merger
            .apply(
                "/dev_A",
                DeviceUpdate {
                    rssi: Some(-50),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(after.token(), None);
    }

    #[test]
    fn the_merger_is_bounded() {
        let mut merger = Merger::default();
        for i in 0..(MAX_DEVICES + 10) {
            merger.apply(
                &format!("/dev_{i}"),
                DeviceUpdate {
                    rssi: Some(-1),
                    ..Default::default()
                },
            );
        }
        assert!(merger.devices.len() <= MAX_DEVICES);
    }

    #[test]
    fn the_advertisement_is_the_contracts_service_data_and_nothing_else() {
        let (uuid, data) = service_data_of(token());
        assert_eq!(uuid, "a642376b-8d80-4796-94ab-c41817c6e2b7");
        assert_eq!(data.len(), 13);
        assert_eq!(data[0], 1);
        assert_eq!(Token::from_payload(&data), Some(token()));
        assert_eq!(ADVERTISEMENT_TYPE, "broadcast");
    }

    #[test]
    fn the_discovery_filter_names_the_service_and_keeps_duplicates() {
        let f = filter_options();
        assert_eq!(f.len(), 3);
        assert!(
            f.contains_key("UUIDs")
                && f.contains_key("Transport")
                && f.contains_key("DuplicateData")
        );
    }
}
