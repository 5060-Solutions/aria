//! Bluetooth proximity on macOS: CoreBluetooth through objc2.
//!
//! The scan hears every advertisement (a filter on the service UUID would miss
//! a Windows desktop, whose single packet carries the service data and no UUID
//! list), so it is the busiest thing this app does: [`may_carry_token`] throws
//! out, before anything is built from them, the advertisements that carry
//! neither service data nor a 128-bit service UUID (most of what is on the air:
//! phones, earbuds, watches, beacons), and [`Advertisement::token`] picks ours
//! out of the rest. The scan is not duty-cycled: the PBX counts devices nearby
//! for 120 seconds after a sighting and a call can start at any moment, so a
//! scan that sleeps would leave a call with no one nearby to offer it to,
//! and the early rejection is what makes leaving it on cheap. CoreBluetooth cannot put
//! service data in an advertisement, so this advertiser sends the service UUID
//! and the token as a UUID (the contract's "token as a UUID" form); it always
//! advertises from a private address the system rotates.
//!
//! Neither role touches CoreBluetooth until `start`, which is when macOS asks
//! the person for permission (NSBluetoothAlwaysUsageDescription in Info.plist).
//! Callbacks run on a private serial queue, never the main thread.

use super::token::SERVICE_UUID;
use super::{
    Activity, Advertisement, Advertiser, BleError, OnAdvertisement, OnProblem, Problem, Scanner,
    Token,
};
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass};
use objc2_core_bluetooth::{
    CBAdvertisementDataOverflowServiceUUIDsKey, CBAdvertisementDataServiceDataKey,
    CBAdvertisementDataServiceUUIDsKey, CBCentralManager, CBCentralManagerDelegate,
    CBCentralManagerScanOptionAllowDuplicatesKey, CBManager, CBManagerAuthorization,
    CBManagerState, CBPeripheral, CBPeripheralManager, CBPeripheralManagerDelegate, CBUUID,
};
use objc2_foundation::{
    NSActivityOptions, NSArray, NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSProcessInfo,
    NSString,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// Wraps an Objective-C object so it can ride into the queue's closure. The
/// objects are used only through methods CoreBluetooth documents as callable
/// from the queue it was given.
struct SendPtr<T>(T);
// SAFETY: see above; CoreBluetooth managers are used from their own serial queue.
unsafe impl<T> Send for SendPtr<T> {}
unsafe impl<T> Sync for SendPtr<T> {}

fn refused(auth: CBManagerAuthorization) -> Option<BleError> {
    if auth == CBManagerAuthorization::Denied {
        Some(BleError::Refused(
            Problem::Permission,
            "Bluetooth is turned off for Aria in System Settings > Privacy & Security > Bluetooth."
                .into(),
        ))
    } else if auth == CBManagerAuthorization::Restricted {
        Some(BleError::Refused(
            Problem::Restricted,
            "Bluetooth is restricted on this Mac.".into(),
        ))
    } else {
        None
    }
}

fn uuid_of(cb: &CBUUID) -> Option<Uuid> {
    // A 128-bit CBUUID prints in full; a 16-bit one prints short and is not ours.
    Uuid::parse_str(&unsafe { cb.UUIDString() }.to_string()).ok()
}

fn cb_uuid(u: &Uuid) -> Retained<CBUUID> {
    unsafe { CBUUID::UUIDWithString(&NSString::from_str(&u.to_string())) }
}

fn uuids_under(data: &NSDictionary<NSString, AnyObject>, key: &NSString) -> Vec<Uuid> {
    let Some(obj) = data.objectForKey(key) else {
        return Vec::new();
    };
    let Some(list) = obj.downcast_ref::<NSArray>() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|o| o.downcast_ref::<CBUUID>().and_then(uuid_of))
        .collect()
}

/// Whether the radio's state is one the person has to act on, and which.
/// Resetting and unknown pass quickly and are not problems.
fn problem_of(state: CBManagerState) -> Option<Problem> {
    if state == CBManagerState::Unauthorized {
        Some(Problem::Permission)
    } else if state == CBManagerState::PoweredOff || state == CBManagerState::Unsupported {
        Some(Problem::NoRadio)
    } else {
        None
    }
}

/// Whether `list` (an NSArray of CBUUID) holds a 128-bit UUID. A CBUUID's data
/// is 2, 4 or 16 bytes; nothing is copied.
fn has_128_bit(list: &AnyObject) -> bool {
    let Some(list) = list.downcast_ref::<NSArray>() else {
        return false;
    };
    list.iter().any(|o| {
        o.downcast_ref::<CBUUID>()
            .is_some_and(|cb| unsafe { cb.data() }.len() == 16)
    })
}

/// Whether an advertisement could carry our token at all: it has service data,
/// or a 128-bit service UUID (the fixed one, the token UUID). Everything else
/// is dropped before [`advertisement`] builds anything from it.
fn may_carry_token(data: &NSDictionary<NSString, AnyObject>) -> bool {
    if data
        .objectForKey(unsafe { CBAdvertisementDataServiceDataKey })
        .is_some()
    {
        return true;
    }
    [unsafe { CBAdvertisementDataServiceUUIDsKey }, unsafe {
        CBAdvertisementDataOverflowServiceUUIDsKey
    }]
    .into_iter()
    .any(|key| {
        data.objectForKey(key)
            .is_some_and(|list| has_128_bit(&list))
    })
}

/// What CoreBluetooth handed over for one discovery, in the neutral form.
fn advertisement(data: &NSDictionary<NSString, AnyObject>, rssi: &NSNumber) -> Advertisement {
    let mut service_uuids = uuids_under(data, unsafe { CBAdvertisementDataServiceUUIDsKey });
    service_uuids.extend(uuids_under(data, unsafe {
        CBAdvertisementDataOverflowServiceUUIDsKey
    }));
    let mut service_data = Vec::new();
    if let Some(obj) = data.objectForKey(unsafe { CBAdvertisementDataServiceDataKey }) {
        if let Some(dict) = obj.downcast_ref::<NSDictionary>() {
            let (keys, values) = dict.to_vecs();
            for (k, v) in keys.iter().zip(values.iter()) {
                let uuid = k.downcast_ref::<CBUUID>().and_then(uuid_of);
                let bytes = v
                    .downcast_ref::<objc2_foundation::NSData>()
                    .map(|d| d.to_vec());
                if let (Some(u), Some(b)) = (uuid, bytes) {
                    service_data.push((u, b));
                }
            }
        }
    }
    // 127 is CoreBluetooth's "not available".
    let rssi = i16::try_from(rssi.as_i32()).ok().filter(|r| *r != 127);
    Advertisement {
        service_uuids,
        service_data,
        rssi,
    }
}

struct CentralIvars {
    on_advertisement: Arc<OnAdvertisement>,
    on_problem: OnProblem,
    active: AtomicBool,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and the class has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "AriaBleCentralDelegate"]
    #[ivars = CentralIvars]
    struct CentralDelegate;

    unsafe impl NSObjectProtocol for CentralDelegate {}

    unsafe impl CBCentralManagerDelegate for CentralDelegate {
        #[unsafe(method(centralManagerDidUpdateState:))]
        fn central_manager_did_update_state(&self, central: &CBCentralManager) {
            if !self.ivars().active.load(Ordering::SeqCst) {
                return;
            }
            let state = unsafe { central.state() };
            (self.ivars().on_problem)(problem_of(state));
            if state == CBManagerState::PoweredOn {
                let key: &NSString = unsafe { CBCentralManagerScanOptionAllowDuplicatesKey };
                let yes = NSNumber::new_bool(true);
                let options = NSDictionary::from_slices(&[key], &[yes.as_ref() as &AnyObject]);
                unsafe { central.scanForPeripheralsWithServices_options(None, Some(&options)) };
            } else {
                log::info!("[ble] scan waiting: Bluetooth is not powered on or not allowed");
            }
        }

        #[unsafe(method(centralManager:didDiscoverPeripheral:advertisementData:RSSI:))]
        fn central_manager_did_discover(
            &self,
            _central: &CBCentralManager,
            _peripheral: &CBPeripheral,
            advertisement_data: &NSDictionary<NSString, AnyObject>,
            rssi: &NSNumber,
        ) {
            if self.ivars().active.load(Ordering::SeqCst) && may_carry_token(advertisement_data) {
                (self.ivars().on_advertisement)(advertisement(advertisement_data, rssi));
            }
        }
    }
);

struct Scanning {
    manager: Retained<CBCentralManager>,
    delegate: Retained<CentralDelegate>,
    // Kept alive for the manager's callbacks.
    _queue: DispatchRetained<DispatchQueue>,
}

pub struct MacScanner {
    active: Mutex<Option<Scanning>>,
}

// SAFETY: the Objective-C objects are only touched under the mutex, and
// CoreBluetooth documents the manager's methods as callable from any thread.
unsafe impl Send for MacScanner {}
unsafe impl Sync for MacScanner {}

impl MacScanner {
    pub fn new() -> Self {
        Self {
            active: Mutex::new(None),
        }
    }
}

impl Scanner for MacScanner {
    fn available(&self) -> bool {
        true
    }

    fn start(
        &self,
        on_advertisement: OnAdvertisement,
        on_problem: OnProblem,
    ) -> Result<(), BleError> {
        let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
        if active.is_some() {
            return Ok(());
        }
        if let Some(e) = refused(unsafe { CBManager::authorization_class() }) {
            return Err(e);
        }
        let delegate = CentralDelegate::alloc().set_ivars(CentralIvars {
            on_advertisement: Arc::new(on_advertisement),
            on_problem,
            active: AtomicBool::new(true),
        });
        let delegate: Retained<CentralDelegate> = unsafe { msg_send![super(delegate), init] };
        let queue = DispatchQueue::new("com.5060solutions.aria.ble.scan", None);
        // Creating the manager is what shows the permission prompt.
        let manager = unsafe {
            CBCentralManager::initWithDelegate_queue(
                CBCentralManager::alloc(),
                Some(ProtocolObject::from_ref(&*delegate)),
                Some(&queue),
            )
        };
        *active = Some(Scanning {
            manager,
            delegate,
            _queue: queue,
        });
        Ok(())
    }

    fn stop(&self) {
        let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(s) = active.take() {
            s.delegate.ivars().active.store(false, Ordering::SeqCst);
            unsafe { s.manager.stopScan() };
        }
    }
}

struct PeripheralIvars {
    token: Token,
    active: AtomicBool,
    /// What is wrong with the radio now, for [`Advertiser::failure`].
    problem: Arc<Mutex<Option<Problem>>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and the class has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "AriaBlePeripheralDelegate"]
    #[ivars = PeripheralIvars]
    struct PeripheralDelegate;

    unsafe impl NSObjectProtocol for PeripheralDelegate {}

    unsafe impl CBPeripheralManagerDelegate for PeripheralDelegate {
        #[unsafe(method(peripheralManagerDidUpdateState:))]
        fn peripheral_manager_did_update_state(&self, peripheral: &CBPeripheralManager) {
            if !self.ivars().active.load(Ordering::SeqCst) {
                return;
            }
            let state = unsafe { peripheral.state() };
            *self
                .ivars()
                .problem
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = problem_of(state);
            if state != CBManagerState::PoweredOn {
                log::info!("[ble] advertising waiting: Bluetooth is not powered on or not allowed");
                return;
            }
            // The service UUID, which a filtered scan matches, and the token
            // as a UUID. No local name, no other keys.
            let uuids = NSArray::from_retained_slice(&[
                cb_uuid(&SERVICE_UUID),
                cb_uuid(&self.ivars().token.to_uuid()),
            ]);
            let key: &NSString = unsafe { CBAdvertisementDataServiceUUIDsKey };
            let data = NSDictionary::from_slices(&[key], &[uuids.as_ref() as &AnyObject]);
            unsafe { peripheral.startAdvertising(Some(&data)) };
        }
    }
);

struct Advertising {
    problem: Arc<Mutex<Option<Problem>>>,
    manager: Retained<CBPeripheralManager>,
    delegate: Retained<PeripheralDelegate>,
    queue: DispatchRetained<DispatchQueue>,
}

pub struct MacAdvertiser {
    active: Mutex<Option<Advertising>>,
}

// SAFETY: as for `MacScanner`.
unsafe impl Send for MacAdvertiser {}
unsafe impl Sync for MacAdvertiser {}

impl MacAdvertiser {
    pub fn new() -> Self {
        Self {
            active: Mutex::new(None),
        }
    }

    fn tear_down(a: Advertising) {
        a.delegate.ivars().active.store(false, Ordering::SeqCst);
        let manager = SendPtr(a.manager);
        // Stop on the manager's own queue; the closure keeps it alive until then.
        a.queue.exec_async(move || {
            let manager = manager;
            unsafe { manager.0.stopAdvertising() };
        });
    }
}

impl Advertiser for MacAdvertiser {
    fn available(&self) -> bool {
        true
    }

    /// A new manager for every token, so the old advertisement is gone before
    /// the new one starts.
    fn start(&self, token: Token) -> Result<(), BleError> {
        let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(old) = active.take() {
            Self::tear_down(old);
        }
        if let Some(e) = refused(unsafe { CBManager::authorization_class() }) {
            return Err(e);
        }
        let problem = Arc::new(Mutex::new(None));
        let delegate = PeripheralDelegate::alloc().set_ivars(PeripheralIvars {
            token,
            active: AtomicBool::new(true),
            problem: Arc::clone(&problem),
        });
        let delegate: Retained<PeripheralDelegate> = unsafe { msg_send![super(delegate), init] };
        let queue = DispatchQueue::new("com.5060solutions.aria.ble.advertise", None);
        // Creating the manager is what shows the permission prompt.
        let manager = unsafe {
            CBPeripheralManager::initWithDelegate_queue(
                CBPeripheralManager::alloc(),
                Some(ProtocolObject::from_ref(&*delegate)),
                Some(&queue),
            )
        };
        *active = Some(Advertising {
            problem,
            manager,
            delegate,
            queue,
        });
        Ok(())
    }

    fn stop(&self) {
        if let Some(a) = self.active.lock().unwrap_or_else(|p| p.into_inner()).take() {
            Self::tear_down(a);
        }
    }

    /// The adapter is off or Bluetooth is not allowed: the manager never
    /// started the advertisement.
    fn failure(&self) -> Option<Problem> {
        let active = self.active.lock().unwrap_or_else(|p| p.into_inner());
        let problem = active
            .as_ref()?
            .problem
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        *problem
    }
}

/// Keeps App Nap from pausing this process while Bluetooth proximity reports
/// run: `NSProcessInfo.beginActivity` with a reason, ended when they stop. It
/// allows the Mac to sleep (the radio and the report stop then, as the
/// contract says).
pub struct AppNapHold {
    token: Mutex<Option<SendPtr<ActivityToken>>>,
}

/// What `beginActivity` hands back, to give to `endActivity`.
type ActivityToken = Retained<ProtocolObject<dyn NSObjectProtocol>>;

impl AppNapHold {
    pub fn new() -> Self {
        Self {
            token: Mutex::new(None),
        }
    }
}

/// `NSActivityUserInitiated` without `NSActivityIdleSystemSleepDisabled`: the
/// app counts as doing something the person asked for (so App Nap leaves it
/// alone) but the Mac may still go to sleep when idle.
const ACTIVITY_OPTIONS: NSActivityOptions = NSActivityOptions::UserInitiatedAllowingIdleSystemSleep;

impl Activity for AppNapHold {
    fn begin(&self, reason: &str) {
        let mut held = self.token.lock().unwrap_or_else(|p| p.into_inner());
        if held.is_some() {
            return;
        }
        let info = NSProcessInfo::processInfo();
        let activity =
            info.beginActivityWithOptions_reason(ACTIVITY_OPTIONS, &NSString::from_str(reason));
        *held = Some(SendPtr(activity));
    }

    fn end(&self) {
        if let Some(activity) = self.token.lock().unwrap_or_else(|p| p.into_inner()).take() {
            unsafe { NSProcessInfo::processInfo().endActivity(&activity.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSData;

    fn dict(entries: &[(&NSString, &AnyObject)]) -> Retained<NSDictionary<NSString, AnyObject>> {
        let keys: Vec<&NSString> = entries.iter().map(|(k, _)| *k).collect();
        let values: Vec<&AnyObject> = entries.iter().map(|(_, v)| *v).collect();
        NSDictionary::from_slices(&keys, &values)
    }

    fn token() -> Token {
        Token::from_hex("00112233445566778899aabb").unwrap()
    }

    #[test]
    fn the_delegates_are_real_classes_that_conform_to_their_protocols() {
        let central = CentralDelegate::alloc().set_ivars(CentralIvars {
            on_advertisement: Arc::new(Box::new(|_| {})),
            on_problem: Arc::new(|_| {}),
            active: AtomicBool::new(false),
        });
        let central: Retained<CentralDelegate> = unsafe { msg_send![super(central), init] };
        let _ = ProtocolObject::<dyn CBCentralManagerDelegate>::from_ref(&*central);
        let peripheral = PeripheralDelegate::alloc().set_ivars(PeripheralIvars {
            token: token(),
            active: AtomicBool::new(false),
            problem: Arc::default(),
        });
        let peripheral: Retained<PeripheralDelegate> =
            unsafe { msg_send![super(peripheral), init] };
        let _ = ProtocolObject::<dyn CBPeripheralManagerDelegate>::from_ref(&*peripheral);
    }

    #[test]
    fn service_data_from_corebluetooth_is_read() {
        let service = cb_uuid(&SERVICE_UUID);
        let data = NSData::with_bytes(&token().payload());
        let by_uuid: Retained<NSDictionary<CBUUID, NSData>> =
            NSDictionary::from_slices(&[&*service], &[&*data]);
        let ad = dict(&[(
            unsafe { CBAdvertisementDataServiceDataKey },
            by_uuid.as_ref() as &AnyObject,
        )]);
        let got = advertisement(&ad, &NSNumber::new_i32(-61));
        assert_eq!(got.rssi, Some(-61));
        assert_eq!(got.token(), Some(token()));
    }

    #[test]
    fn the_token_uuid_beside_the_service_uuid_is_read() {
        let uuids =
            NSArray::from_retained_slice(&[cb_uuid(&SERVICE_UUID), cb_uuid(&token().to_uuid())]);
        let ad = dict(&[(
            unsafe { CBAdvertisementDataServiceUUIDsKey },
            uuids.as_ref() as &AnyObject,
        )]);
        let got = advertisement(&ad, &NSNumber::new_i32(127));
        assert_eq!(got.rssi, None, "127 is CoreBluetooth's no reading");
        assert_eq!(got.token(), Some(token()));
    }

    #[test]
    fn advertisements_with_no_service_data_or_128_bit_uuid_are_rejected_early() {
        let short = NSArray::from_retained_slice(&[unsafe {
            CBUUID::UUIDWithString(&NSString::from_str("180F"))
        }]);
        let only_short = dict(&[(
            unsafe { CBAdvertisementDataServiceUUIDsKey },
            short.as_ref() as &AnyObject,
        )]);
        assert!(
            !may_carry_token(&only_short),
            "a heart-rate monitor's 16-bit UUID"
        );
        assert!(!may_carry_token(&dict(&[])), "a bare advertisement");
        let name = NSString::from_str("AirPods");
        let named = dict(&[(
            unsafe { objc2_core_bluetooth::CBAdvertisementDataLocalNameKey },
            name.as_ref() as &AnyObject,
        )]);
        assert!(!may_carry_token(&named));
    }

    #[test]
    fn advertisements_that_may_carry_the_token_are_kept() {
        let wide = NSArray::from_retained_slice(&[cb_uuid(&SERVICE_UUID)]);
        let ad = dict(&[(
            unsafe { CBAdvertisementDataServiceUUIDsKey },
            wide.as_ref() as &AnyObject,
        )]);
        assert!(may_carry_token(&ad), "the fixed UUID");
        let overflow = dict(&[(
            unsafe { CBAdvertisementDataOverflowServiceUUIDsKey },
            wide.as_ref() as &AnyObject,
        )]);
        assert!(
            may_carry_token(&overflow),
            "the overflow area, where the token UUID can land"
        );
        let service = cb_uuid(&SERVICE_UUID);
        let data = NSData::with_bytes(&token().payload());
        let by_uuid: Retained<NSDictionary<CBUUID, NSData>> =
            NSDictionary::from_slices(&[&*service], &[&*data]);
        let with_data = dict(&[(
            unsafe { CBAdvertisementDataServiceDataKey },
            by_uuid.as_ref() as &AnyObject,
        )]);
        assert!(
            may_carry_token(&with_data),
            "a Windows desktop's service data"
        );
    }

    #[test]
    fn the_app_nap_hold_begins_once_and_ends_cleanly() {
        let hold = AppNapHold::new();
        hold.begin("test");
        hold.begin("test again");
        assert!(hold.token.lock().unwrap().is_some(), "an activity is held");
        hold.end();
        assert!(hold.token.lock().unwrap().is_none(), "and released");
        hold.end();
    }

    #[test]
    fn the_radio_states_the_person_must_act_on_are_problems() {
        assert_eq!(
            problem_of(CBManagerState::Unauthorized),
            Some(Problem::Permission)
        );
        assert_eq!(
            problem_of(CBManagerState::PoweredOff),
            Some(Problem::NoRadio)
        );
        assert_eq!(
            problem_of(CBManagerState::Unsupported),
            Some(Problem::NoRadio)
        );
        assert_eq!(problem_of(CBManagerState::PoweredOn), None);
        assert_eq!(
            problem_of(CBManagerState::Resetting),
            None,
            "a moment, not a problem"
        );
    }

    #[test]
    fn short_uuids_and_other_advertisements_are_not_ours() {
        let short = NSArray::from_retained_slice(&[unsafe {
            CBUUID::UUIDWithString(&NSString::from_str("180F"))
        }]);
        let ad = dict(&[(
            unsafe { CBAdvertisementDataServiceUUIDsKey },
            short.as_ref() as &AnyObject,
        )]);
        assert_eq!(advertisement(&ad, &NSNumber::new_i32(-50)).token(), None);
        let empty = dict(&[]);
        assert_eq!(advertisement(&empty, &NSNumber::new_i32(-50)).token(), None);
    }
}
