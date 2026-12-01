//! The hidapi-backed bus. Everything decided about the devices lives in
//! `hub`; this file only translates between hidapi and the hub's traits.

use std::ffi::CString;

use hidapi::{HidApi, HidDevice};

use super::hub::{DeviceInfo, HidBus, HidPort};

/// The Telephony usage page, the top-level usage of a headset interface.
/// Filtering on it is what keeps keyboards and mice from being opened.
const TELEPHONY_PAGE: u16 = 0x0B;

pub struct HidApiBus {
    api: HidApi,
}

impl HidApiBus {
    pub fn new() -> Result<Self, String> {
        HidApi::new()
            .map(|api| Self { api })
            .map_err(|e| e.to_string())
    }
}

impl HidBus for HidApiBus {
    fn enumerate(&mut self) -> Vec<DeviceInfo> {
        if self.api.refresh_devices().is_err() {
            return Vec::new();
        }
        self.api
            .device_list()
            .filter(|d| d.usage_page() == TELEPHONY_PAGE)
            .map(|d| DeviceInfo {
                key: d.path().to_string_lossy().into_owned(),
            })
            .collect()
    }

    fn open(&mut self, key: &str) -> Option<Box<dyn HidPort>> {
        let path = CString::new(key).ok()?;
        let device = self.api.open_path(&path).ok()?;
        // Reads are polled from the worker, never blocking on a quiet headset.
        device.set_blocking_mode(false).ok()?;
        Some(Box::new(Port(device)))
    }
}

struct Port(HidDevice);

impl HidPort for Port {
    fn report_descriptor(&mut self) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; 4096];
        let n = self.0.get_report_descriptor(&mut buf).ok()?;
        buf.truncate(n);
        Some(buf)
    }

    fn read_report(&mut self) -> Result<Option<Vec<u8>>, ()> {
        let mut buf = [0u8; 256];
        match self.0.read_timeout(&mut buf, 0) {
            Ok(0) => Ok(None),
            Ok(n) => Ok(Some(buf[..n].to_vec())),
            Err(_) => Err(()),
        }
    }

    fn write_report(&mut self, report: &[u8]) -> Result<(), ()> {
        self.0.write(report).map(|_| ()).map_err(|_| ())
    }
}
