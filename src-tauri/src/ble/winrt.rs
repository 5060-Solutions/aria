//! Bluetooth proximity on Windows: the WinRT advertisement publisher and
//! watcher (`windows` crate).
//!
//! What the Windows API does not offer, and what that costs (see the PR):
//!
//! - It has no scan response. The publisher sends one packet, and the service
//!   data section (2 + 16 + 13 = 31 bytes) fills it, so the UUID list the
//!   contract puts in the advertising data cannot go beside it. An Android or
//!   desktop scanner finds the token by its service data; an iPhone's
//!   background scan, which filters on the UUID list, will not see this device.
//! - The address is the stack's choice. The publisher is stopped and a new one
//!   started at every rotation, which is the only lever there is.
//!
//! The scan is filtered by the stack, so the machine is not woken for every
//! advertisement in the room: one watcher matches the service-data pattern of
//! the contract (AD type 0x21 and the service UUID), which is what a Windows
//! advertiser sends, and runs passively since that is one packet; the other
//! matches the service UUID in the advertisement's UUID list, which is what an
//! Android phone or a Mac sends, and runs actively because their token is in
//! the scan response (and a Mac's token UUID rides beside the fixed UUID).
//! [`Advertisement::token`] still picks ours out of what arrives, so a stack
//! that does not honor the filter costs power, not correctness.

use super::token::{service_data_pattern, service_data_section, SERVICE_UUID};
use super::{
    problem_of_bluetooth_error, Advertisement, Advertiser, BleError, OnAdvertisement, OnProblem,
    Problem, Scanner, Token,
};
use std::sync::{Arc, Mutex};
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementBytePattern, BluetoothLEAdvertisementDataSection,
    BluetoothLEAdvertisementFilter, BluetoothLEAdvertisementPublisher,
    BluetoothLEAdvertisementPublisherStatus,
    BluetoothLEAdvertisementPublisherStatusChangedEventArgs,
    BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
    BluetoothLEAdvertisementWatcherStoppedEventArgs, BluetoothLEScanningMode,
};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

/// The AD type of "Service Data - 128-bit UUID".
const SERVICE_DATA_128: u8 = 0x21;

/// Make sure WinRT can be used on this thread. Already initialized, or
/// initialized the other way, is fine and is not an error here.
fn init_winrt() {
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
}

/// E_ACCESSDENIED, which is what WinRT answers when the person has turned
/// Bluetooth access off for apps in Settings > Privacy.
const E_ACCESSDENIED: i32 = 0x8007_0005_u32 as i32;

fn refused(e: &windows::core::Error) -> BleError {
    let problem = if e.code().0 == E_ACCESSDENIED {
        Problem::Permission
    } else {
        Problem::Other
    };
    BleError::Refused(problem, e.message())
}

/// A watcher that matches the contract's service data under our UUID.
fn data_filter() -> windows::core::Result<BluetoothLEAdvertisementFilter> {
    let (kind, prefix) = service_data_pattern();
    let pattern = BluetoothLEAdvertisementBytePattern::new()?;
    pattern.SetDataType(kind)?;
    pattern.SetOffset(0)?;
    pattern.SetData(&buffer_of(&prefix)?)?;
    let filter = BluetoothLEAdvertisementFilter::new()?;
    filter.BytePatterns()?.Append(&pattern)?;
    Ok(filter)
}

/// A watcher that matches our service UUID in the UUID list.
fn uuid_filter() -> windows::core::Result<BluetoothLEAdvertisementFilter> {
    let filter = BluetoothLEAdvertisementFilter::new()?;
    filter
        .Advertisement()?
        .ServiceUuids()?
        .Append(windows::core::GUID::from_u128(SERVICE_UUID.as_u128()))?;
    Ok(filter)
}

fn buffer_of(bytes: &[u8]) -> windows::core::Result<IBuffer> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(bytes)?;
    writer.DetachBuffer()
}

fn bytes_of(buffer: &IBuffer) -> windows::core::Result<Vec<u8>> {
    let reader = DataReader::FromBuffer(buffer)?;
    let mut bytes = vec![0u8; reader.UnconsumedBufferLength()? as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(bytes)
}

fn advertisement(
    args: &BluetoothLEAdvertisementReceivedEventArgs,
) -> windows::core::Result<Advertisement> {
    let sections = args.Advertisement()?.DataSections()?;
    let mut raw = Vec::new();
    for section in sections {
        raw.push((section.DataType()?, bytes_of(&section.Data()?)?));
    }
    // 127 is "not available" in the Bluetooth specification.
    let rssi = args.RawSignalStrengthInDBm().ok().filter(|r| *r != 127);
    Ok(Advertisement::from_sections(
        raw.iter().map(|(t, d)| (*t, d.as_slice())),
        rssi,
    ))
}

pub struct WinScanner {
    watchers: Mutex<Vec<(BluetoothLEAdvertisementWatcher, i64, i64)>>,
}

impl WinScanner {
    pub fn new() -> Self {
        Self {
            watchers: Mutex::new(Vec::new()),
        }
    }

    /// One filtered watcher. Passive hears one-packet advertisers (Windows);
    /// active also asks for scan responses (Android, which keeps the token
    /// there).
    fn watcher(
        filter: BluetoothLEAdvertisementFilter,
        mode: BluetoothLEScanningMode,
        on_advertisement: &Arc<OnAdvertisement>,
        on_problem: &OnProblem,
    ) -> windows::core::Result<(BluetoothLEAdvertisementWatcher, i64, i64)> {
        let watcher = BluetoothLEAdvertisementWatcher::new()?;
        watcher.SetScanningMode(mode)?;
        watcher.SetAdvertisementFilter(&filter)?;
        let on_ad = Arc::clone(on_advertisement);
        let handler = TypedEventHandler::new(
            move |_: windows::core::Ref<BluetoothLEAdvertisementWatcher>,
                  args: windows::core::Ref<BluetoothLEAdvertisementReceivedEventArgs>| {
                if let Ok(args) = args.ok() {
                    if let Ok(ad) = advertisement(args) {
                        on_ad(ad);
                    }
                }
                Ok(())
            },
        );
        let received = watcher.Received(&handler)?;
        // The stack stops a watcher it cannot run (adapter removed or turned
        // off, access taken away) and says why here.
        let on_problem = Arc::clone(on_problem);
        let stopped = TypedEventHandler::new(
            move |_: windows::core::Ref<BluetoothLEAdvertisementWatcher>,
                  args: windows::core::Ref<BluetoothLEAdvertisementWatcherStoppedEventArgs>| {
                if let Ok(args) = args.ok() {
                    if let Some(p) = problem_of_bluetooth_error(args.Error()?.0) {
                        on_problem(Some(p));
                    }
                }
                Ok(())
            },
        );
        let stopped_token = watcher.Stopped(&stopped)?;
        if let Err(e) = watcher.Start() {
            let _ = watcher.RemoveReceived(received);
            let _ = watcher.RemoveStopped(stopped_token);
            return Err(e);
        }
        Ok((watcher, received, stopped_token))
    }
}

impl Scanner for WinScanner {
    fn available(&self) -> bool {
        true
    }

    fn start(
        &self,
        on_advertisement: OnAdvertisement,
        on_problem: OnProblem,
    ) -> Result<(), BleError> {
        let mut slot = self.watchers.lock().unwrap_or_else(|p| p.into_inner());
        if !slot.is_empty() {
            return Ok(());
        }
        init_winrt();
        let on_advertisement = Arc::new(on_advertisement);
        let data = Self::watcher(
            data_filter().map_err(|e| refused(&e))?,
            BluetoothLEScanningMode::Passive,
            &on_advertisement,
            &on_problem,
        )
        .map_err(|e| refused(&e))?;
        let uuids = match Self::watcher(
            uuid_filter().map_err(|e| refused(&e))?,
            BluetoothLEScanningMode::Active,
            &on_advertisement,
            &on_problem,
        ) {
            Ok(w) => w,
            Err(e) => {
                let _ = data.0.Stop();
                return Err(refused(&e));
            }
        };
        slot.push(data);
        slot.push(uuids);
        Ok(())
    }

    fn stop(&self) {
        for (watcher, received, stopped) in self
            .watchers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .drain(..)
        {
            let _ = watcher.Stop();
            let _ = watcher.RemoveReceived(received);
            let _ = watcher.RemoveStopped(stopped);
        }
    }
}

struct ActivePublisher {
    publisher: BluetoothLEAdvertisementPublisher,
    aborted: Arc<Mutex<Option<Problem>>>,
}

pub struct WinAdvertiser {
    publisher: Mutex<Option<ActivePublisher>>,
}

impl WinAdvertiser {
    pub fn new() -> Self {
        Self {
            publisher: Mutex::new(None),
        }
    }

    fn build(
        token: Token,
        aborted: &Arc<Mutex<Option<Problem>>>,
    ) -> windows::core::Result<BluetoothLEAdvertisementPublisher> {
        let publisher = BluetoothLEAdvertisementPublisher::new()?;
        let section = BluetoothLEAdvertisementDataSection::new()?;
        section.SetDataType(SERVICE_DATA_128)?;
        section.SetData(&buffer_of(&service_data_section(token))?)?;
        publisher
            .Advertisement()?
            .DataSections()?
            .Append(&section)?;
        // A beacon: not connectable, no name, no manufacturer data. If the
        // stack refuses the packet the status changes to Aborted some time
        // after Start returned; keep why, for the rotation to take the
        // advertisement off the air and for the settings screen to say so.
        let aborted = Arc::clone(aborted);
        let on_status = TypedEventHandler::new(
            move |_: windows::core::Ref<BluetoothLEAdvertisementPublisher>,
                  args: windows::core::Ref<
                BluetoothLEAdvertisementPublisherStatusChangedEventArgs,
            >| {
                if let Ok(args) = args.ok() {
                    if args.Status()? == BluetoothLEAdvertisementPublisherStatus::Aborted {
                        let code = args.Error().map_or(4, |e| e.0);
                        log::warn!(
                            "[ble] advertising was aborted by Windows (Bluetooth error {code})"
                        );
                        *aborted.lock().unwrap_or_else(|p| p.into_inner()) =
                            Some(problem_of_bluetooth_error(code).unwrap_or(Problem::Other));
                    }
                }
                Ok(())
            },
        );
        publisher.StatusChanged(&on_status)?;
        Ok(publisher)
    }
}

impl Advertiser for WinAdvertiser {
    fn available(&self) -> bool {
        true
    }

    /// A new publisher for every token, so the old advertisement is gone before
    /// the new one starts.
    fn start(&self, token: Token) -> Result<(), BleError> {
        let mut slot = self.publisher.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(old) = slot.take() {
            let _ = old.publisher.Stop();
        }
        init_winrt();
        let aborted = Arc::new(Mutex::new(None));
        let publisher = Self::build(token, &aborted).map_err(|e| refused(&e))?;
        publisher.Start().map_err(|e| refused(&e))?;
        *slot = Some(ActivePublisher { publisher, aborted });
        Ok(())
    }

    fn stop(&self) {
        if let Some(active) = self
            .publisher
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            let _ = active.publisher.Stop();
        }
    }

    fn failure(&self) -> Option<Problem> {
        let slot = self.publisher.lock().unwrap_or_else(|p| p.into_inner());
        let aborted = slot
            .as_ref()?
            .aborted
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        *aborted
    }
}
