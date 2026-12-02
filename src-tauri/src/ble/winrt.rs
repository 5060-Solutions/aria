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
//! The watcher scans actively (so scan responses arrive), with no filter, and
//! [`Advertisement::token`] picks ours out.

use super::token::service_data_section;
use super::{Advertisement, Advertiser, BleError, OnAdvertisement, Scanner, Token};
use std::sync::Mutex;
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementDataSection, BluetoothLEAdvertisementPublisher,
    BluetoothLEAdvertisementPublisherStatus, BluetoothLEAdvertisementPublisherStatusChangedEventArgs,
    BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
    BluetoothLEScanningMode,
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

fn refused(e: &windows::core::Error) -> BleError {
    BleError::Refused(e.message())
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

fn advertisement(args: &BluetoothLEAdvertisementReceivedEventArgs) -> windows::core::Result<Advertisement> {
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
    watcher: Mutex<Option<(BluetoothLEAdvertisementWatcher, i64)>>,
}

impl WinScanner {
    pub fn new() -> Self {
        Self { watcher: Mutex::new(None) }
    }
}

impl Scanner for WinScanner {
    fn available(&self) -> bool {
        true
    }

    fn start(&self, on_advertisement: OnAdvertisement) -> Result<(), BleError> {
        let mut slot = self.watcher.lock().unwrap_or_else(|p| p.into_inner());
        if slot.is_some() {
            return Ok(());
        }
        init_winrt();
        let watcher = BluetoothLEAdvertisementWatcher::new().map_err(|e| refused(&e))?;
        // Active, so a scan response (where the service data is) is asked for.
        watcher
            .SetScanningMode(BluetoothLEScanningMode::Active)
            .map_err(|e| refused(&e))?;
        let handler = TypedEventHandler::new(
            move |_: windows::core::Ref<BluetoothLEAdvertisementWatcher>,
                  args: windows::core::Ref<BluetoothLEAdvertisementReceivedEventArgs>| {
                if let Ok(args) = args.ok() {
                    if let Ok(ad) = advertisement(args) {
                        on_advertisement(ad);
                    }
                }
                Ok(())
            },
        );
        let token = watcher.Received(&handler).map_err(|e| refused(&e))?;
        if let Err(e) = watcher.Start() {
            let _ = watcher.RemoveReceived(token);
            return Err(refused(&e));
        }
        *slot = Some((watcher, token));
        Ok(())
    }

    fn stop(&self) {
        if let Some((watcher, token)) = self.watcher.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let _ = watcher.Stop();
            let _ = watcher.RemoveReceived(token);
        }
    }
}

pub struct WinAdvertiser {
    publisher: Mutex<Option<BluetoothLEAdvertisementPublisher>>,
}

impl WinAdvertiser {
    pub fn new() -> Self {
        Self { publisher: Mutex::new(None) }
    }

    fn build(token: Token) -> windows::core::Result<BluetoothLEAdvertisementPublisher> {
        let publisher = BluetoothLEAdvertisementPublisher::new()?;
        let section = BluetoothLEAdvertisementDataSection::new()?;
        section.SetDataType(SERVICE_DATA_128)?;
        section.SetData(&buffer_of(&service_data_section(token))?)?;
        publisher.Advertisement()?.DataSections()?.Append(&section)?;
        // A beacon: not connectable, no name, no manufacturer data. If the
        // stack refuses the packet the status changes to Aborted; say so.
        let on_status = TypedEventHandler::new(
            |_: windows::core::Ref<BluetoothLEAdvertisementPublisher>,
             args: windows::core::Ref<BluetoothLEAdvertisementPublisherStatusChangedEventArgs>| {
                if let Ok(args) = args.ok() {
                    if args.Status()? == BluetoothLEAdvertisementPublisherStatus::Aborted {
                        log::warn!("[ble] advertising was aborted by Windows: {:?}", args.Error());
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
            let _ = old.Stop();
        }
        init_winrt();
        let publisher = Self::build(token).map_err(|e| refused(&e))?;
        publisher.Start().map_err(|e| refused(&e))?;
        *slot = Some(publisher);
        Ok(())
    }

    fn stop(&self) {
        if let Some(p) = self.publisher.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let _ = p.Stop();
        }
    }
}
