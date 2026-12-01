//! Keeping track of every telephony headset that is plugged in: attaching new
//! ones, dropping unplugged ones, turning button reports into call actions and
//! call state into lamp reports.
//!
//! The hub talks to the operating system only through [`HidBus`] and
//! [`HidPort`], so the attach, detach and LED logic is tested with fake devices.
//! The hidapi-backed implementation lives in `backend`.

use std::collections::HashSet;

use super::descriptor::{bit_at, set_bit, Direction, Layout, Usage};
use super::telephony::{
    action_for_report, lamp_values, lamps_for, CallState, HeadsetAction, Lamps,
};

/// A HID device as the bus lists it. `key` is stable for as long as the
/// device stays attached, for example its OS path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub key: String,
}

/// The operating system's view of HID devices.
pub trait HidBus {
    fn enumerate(&mut self) -> Vec<DeviceInfo>;
    /// `None` when the device cannot be opened right now (busy, permission).
    fn open(&mut self, key: &str) -> Option<Box<dyn HidPort>>;
}

/// One open device.
pub trait HidPort {
    fn report_descriptor(&mut self) -> Option<Vec<u8>>;
    /// The next pending input report, without blocking. `Ok(None)` when
    /// nothing is pending; `Err` when the device has gone away.
    fn read_report(&mut self) -> Result<Option<Vec<u8>>, ()>;
    fn write_report(&mut self, report: &[u8]) -> Result<(), ()>;
}

/// Changes a button reports, and the value each button had before.
#[derive(Debug, Default)]
struct Buttons {
    last: Vec<(Usage, bool)>,
}

impl Buttons {
    /// Decode one input report and return only the buttons whose value
    /// changed since the previous report, as `(usage, value, momentary)`.
    fn changes(&mut self, layout: &Layout, report: &[u8]) -> Vec<(Usage, bool, bool)> {
        let (id, payload) = if layout.uses_report_ids() {
            match report.split_first() {
                Some((id, rest)) => (*id, rest),
                None => return Vec::new(),
            }
        } else {
            (0, report)
        };
        let mut out = Vec::new();
        for field in layout.inputs.iter().filter(|f| f.report_id == id) {
            let value = bit_at(payload, field.bit);
            let before = self
                .last
                .iter()
                .find(|(u, _)| *u == field.usage)
                .is_some_and(|(_, v)| *v);
            if value != before {
                out.push((field.usage, value, field.momentary));
            }
            match self.last.iter_mut().find(|(u, _)| *u == field.usage) {
                Some(entry) => entry.1 = value,
                None => self.last.push((field.usage, value)),
            }
        }
        out
    }
}

/// Lamp reports for a device: one payload per output report id, sized from
/// the descriptor. Returned as `(report id, payload)`.
pub fn lamp_reports(layout: &Layout, lamps: Lamps) -> Vec<(u8, Vec<u8>)> {
    let values = lamp_values(lamps);
    let mut ids: Vec<u8> = layout.outputs.iter().map(|f| f.report_id).collect();
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter()
        .map(|id| {
            let len = layout.report_len(Direction::Output, id).unwrap_or(0);
            let mut payload = vec![0u8; len];
            for field in layout.outputs.iter().filter(|f| f.report_id == id) {
                let on = values
                    .iter()
                    .find(|(u, _)| *u == field.usage)
                    .is_some_and(|(_, v)| *v);
                set_bit(&mut payload, field.bit, on);
            }
            (id, payload)
        })
        .collect()
}

/// The bytes for `write()`: hidapi takes the report id as the first byte of
/// the buffer, so a device without report ids gets `0x00` there. Sending the
/// payload alone would make its first byte (the lamp bits) the report id.
pub fn frame(id: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 1);
    out.push(id);
    out.extend_from_slice(payload);
    out
}

/// The framed output reports for `lamps`, ready to write. The worker frames
/// each report as it sends it; this is the whole set, for the framing tests.
#[cfg(test)]
pub fn lamp_frames(layout: &Layout, lamps: Lamps) -> Vec<Vec<u8>> {
    lamp_reports(layout, lamps)
        .into_iter()
        .map(|(id, payload)| frame(id, &payload))
        .collect()
}

struct Attached {
    key: String,
    port: Box<dyn HidPort>,
    layout: Layout,
    buttons: Buttons,
    /// The last lamp payload written per report id, so unchanged lamps are not
    /// re-sent on every tick.
    sent: Vec<(u8, Vec<u8>)>,
}

/// Attached headsets and the rules for them.
#[derive(Default)]
pub struct Hub {
    attached: Vec<Attached>,
    /// Devices opened and found to have no telephony button. Not reopened
    /// until they disappear, so a keyboard is not probed every tick.
    rejected: HashSet<String>,
}

/// What one tick produced: call actions to perform, in the order the buttons
/// were pressed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TickOutput {
    pub actions: Vec<HeadsetAction>,
    /// How many headsets are attached now.
    pub attached: usize,
}

impl Hub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Attach new devices, detach unplugged ones, read pending button reports
    /// and push the lamps for `state`.
    pub fn tick(&mut self, bus: &mut dyn HidBus, state: CallState) -> TickOutput {
        let listed = bus.enumerate();
        let present: HashSet<&str> = listed.iter().map(|d| d.key.as_str()).collect();

        self.attached.retain(|a| present.contains(a.key.as_str()));
        self.rejected.retain(|k| present.contains(k.as_str()));

        for device in &listed {
            if self.rejected.contains(&device.key)
                || self.attached.iter().any(|a| a.key == device.key)
            {
                continue;
            }
            let Some(mut port) = bus.open(&device.key) else {
                continue;
            };
            let layout = port
                .report_descriptor()
                .map(|d| Layout::parse(&d))
                .unwrap_or_default();
            if layout
                .inputs
                .iter()
                .any(|f| super::telephony::is_telephony_button(f.usage))
            {
                self.attached.push(Attached {
                    key: device.key.clone(),
                    port,
                    layout,
                    buttons: Buttons::default(),
                    sent: Vec::new(),
                });
            } else {
                self.rejected.insert(device.key.clone());
            }
        }

        let mut actions = Vec::new();
        let lamps = lamps_for(state);
        self.attached.retain_mut(|a| {
            // A device that errors on read is gone; drop it this tick.
            loop {
                match a.port.read_report() {
                    Ok(Some(report)) => {
                        for (usage, value, momentary) in a.buttons.changes(&a.layout, &report) {
                            if let Some(action) = action_for_report(usage, value, momentary, state)
                            {
                                actions.push(action);
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(()) => return false,
                }
            }
            for (id, payload) in lamp_reports(&a.layout, lamps) {
                if a.sent.iter().any(|(i, p)| *i == id && *p == payload) {
                    continue;
                }
                if a.port.write_report(&frame(id, &payload)).is_err() {
                    return false;
                }
                match a.sent.iter_mut().find(|(i, _)| *i == id) {
                    Some(entry) => entry.1 = payload,
                    None => a.sent.push((id, payload)),
                }
            }
            true
        });

        TickOutput {
            actions,
            attached: self.attached.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::telephony::CallPhase;
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Headset without report ids: bit 0 hook, bit 1 mute, bit 2 flash; LEDs
    /// off-hook bit 0 and ring bit 1, in one output byte.
    const DESC: &[u8] = &[
        0x05, 0x0B, 0x09, 0x20, 0x09, 0x2F, 0x09, 0x21, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95,
        0x03, 0x81, 0x02, 0x95, 0x05, 0x81, 0x03, 0x05, 0x08, 0x09, 0x17, 0x09, 0x18, 0x95, 0x02,
        0x91, 0x02, 0x95, 0x06, 0x91, 0x03,
    ];

    /// A keyboard: no telephony buttons.
    const KEYBOARD: &[u8] = &[0x05, 0x01, 0x09, 0x06, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02];

    #[derive(Default)]
    struct PortLog {
        reads: Vec<Result<Option<Vec<u8>>, ()>>,
        writes: Vec<Vec<u8>>,
        descriptor: Vec<u8>,
    }

    struct FakePort(Rc<RefCell<PortLog>>);

    impl HidPort for FakePort {
        fn report_descriptor(&mut self) -> Option<Vec<u8>> {
            Some(self.0.borrow().descriptor.clone())
        }
        fn read_report(&mut self) -> Result<Option<Vec<u8>>, ()> {
            let mut log = self.0.borrow_mut();
            if log.reads.is_empty() {
                Ok(None)
            } else {
                log.reads.remove(0)
            }
        }
        fn write_report(&mut self, report: &[u8]) -> Result<(), ()> {
            self.0.borrow_mut().writes.push(report.to_vec());
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeBus {
        devices: Vec<(String, Rc<RefCell<PortLog>>)>,
    }

    impl FakeBus {
        fn plug(&mut self, key: &str, descriptor: &[u8]) -> Rc<RefCell<PortLog>> {
            let log = Rc::new(RefCell::new(PortLog {
                descriptor: descriptor.to_vec(),
                ..Default::default()
            }));
            self.devices.push((key.to_string(), log.clone()));
            log
        }
        fn unplug(&mut self, key: &str) {
            self.devices.retain(|(k, _)| k != key);
        }
    }

    impl HidBus for FakeBus {
        fn enumerate(&mut self) -> Vec<DeviceInfo> {
            self.devices
                .iter()
                .map(|(k, _)| DeviceInfo { key: k.clone() })
                .collect()
        }
        fn open(&mut self, key: &str) -> Option<Box<dyn HidPort>> {
            self.devices
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, log)| Box::new(FakePort(log.clone())) as Box<dyn HidPort>)
        }
    }

    const IDLE: CallState = CallState {
        phase: CallPhase::Idle,
        muted: false,
        held: false,
    };
    const RINGING: CallState = CallState {
        phase: CallPhase::Ringing,
        muted: false,
        held: false,
    };

    #[test]
    fn a_lifted_handset_answers_a_ringing_call() {
        let mut bus = FakeBus::default();
        let log = bus.plug("hs-1", DESC);
        let mut hub = Hub::new();
        hub.tick(&mut bus, RINGING);
        // Hook switch is bit 0 of the payload.
        log.borrow_mut().reads.push(Ok(Some(vec![0b0000_0001])));
        let out = hub.tick(&mut bus, RINGING);
        assert_eq!(out.actions, vec![HeadsetAction::Answer]);
        assert_eq!(out.attached, 1);
    }

    #[test]
    fn a_held_button_is_one_action_not_one_per_report() {
        let mut bus = FakeBus::default();
        let log = bus.plug("hs-1", DESC);
        let mut hub = Hub::new();
        let call = CallState {
            phase: CallPhase::InCall,
            ..IDLE
        };
        hub.tick(&mut bus, call);
        log.borrow_mut().reads.push(Ok(Some(vec![0b010]))); // mute down
        log.borrow_mut().reads.push(Ok(Some(vec![0b010]))); // still down
        log.borrow_mut().reads.push(Ok(Some(vec![0b000]))); // up
        let out = hub.tick(&mut bus, call);
        assert_eq!(out.actions, vec![HeadsetAction::ToggleMute]);
    }

    #[test]
    fn keyboards_are_never_attached() {
        let mut bus = FakeBus::default();
        bus.plug("kbd", KEYBOARD);
        let mut hub = Hub::new();
        let out = hub.tick(&mut bus, IDLE);
        assert_eq!(out.attached, 0);
        assert!(out.actions.is_empty());
    }

    #[test]
    fn lamps_are_written_on_change_only() {
        let mut bus = FakeBus::default();
        let log = bus.plug("hs-1", DESC);
        let mut hub = Hub::new();
        // The first tick sends the idle lamps, so a headset left lit by an earlier
        // session goes dark. Then only changes are sent.
        hub.tick(&mut bus, IDLE);
        hub.tick(&mut bus, RINGING);
        hub.tick(&mut bus, RINGING);
        // Ring lamp is bit 1 of the single output byte. Without report ids the
        // report starts with the id byte 0x00, which hidapi's write() requires.
        assert_eq!(
            log.borrow().writes,
            vec![vec![0x00, 0b00], vec![0x00, 0b10]]
        );
    }

    /// A headset whose input and output reports carry report id 5: the Hook
    /// Switch is one input bit, Off-Hook and Ring are two output bits.
    const LAMPS_WITH_ID: &[u8] = &[
        0x05, 0x0B, // Usage Page (Telephony)
        0x85, 0x05, // Report ID (5)
        0x09, 0x20, // Usage (Hook Switch)
        0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x01, 0x81, 0x02, // Input, 1 bit
        0x05, 0x08, // Usage Page (LED)
        0x09, 0x17, 0x09, 0x18, // Usage (Off-Hook), Usage (Ring)
        0x95, 0x02, 0x91, 0x02, // Output, 2 bits
    ];

    #[test]
    fn lamp_reports_start_with_the_devices_own_report_id() {
        let mut bus = FakeBus::default();
        let log = bus.plug("id", LAMPS_WITH_ID);
        let mut hub = Hub::new();
        hub.tick(&mut bus, IDLE);
        hub.tick(&mut bus, RINGING);
        // Ring is bit 1 of the payload, and the report is prefixed with 5.
        assert_eq!(log.borrow().writes, vec![vec![5, 0b00], vec![5, 0b10]]);
    }

    #[test]
    fn lamp_framing_matches_the_report_id_rule() {
        // Without ids the id byte is 0; with ids it is the report's own id.
        let plain = Layout::parse(DESC);
        let ids = Layout::parse(LAMPS_WITH_ID);
        let ring = Lamps {
            ring: true,
            ..Default::default()
        };
        assert_eq!(lamp_frames(&plain, ring), vec![vec![0x00, 0b10]]);
        assert_eq!(lamp_frames(&ids, ring), vec![vec![5, 0b10]]);
    }

    #[test]
    fn unplugging_drops_the_device_and_replugging_reattaches_it() {
        let mut bus = FakeBus::default();
        bus.plug("hs-1", DESC);
        let mut hub = Hub::new();
        assert_eq!(hub.tick(&mut bus, IDLE).attached, 1);
        bus.unplug("hs-1");
        assert_eq!(hub.tick(&mut bus, IDLE).attached, 0);
        bus.plug("hs-1", DESC);
        assert_eq!(hub.tick(&mut bus, IDLE).attached, 1);
    }

    #[test]
    fn two_headsets_both_get_lamps_and_both_send_actions() {
        let mut bus = FakeBus::default();
        let a = bus.plug("a", DESC);
        let b = bus.plug("b", DESC);
        let mut hub = Hub::new();
        hub.tick(&mut bus, IDLE);
        // b lifts its handset while idle: no action, the lift is only noted.
        b.borrow_mut().reads.push(Ok(Some(vec![0b001])));
        assert!(hub.tick(&mut bus, IDLE).actions.is_empty());
        let call = CallState {
            phase: CallPhase::InCall,
            ..IDLE
        };
        a.borrow_mut().reads.push(Ok(Some(vec![0b100]))); // a: flash
        b.borrow_mut().reads.push(Ok(Some(vec![0b000]))); // b: replace handset
        let out = hub.tick(&mut bus, call);
        assert_eq!(out.attached, 2);
        assert_eq!(
            out.actions,
            vec![HeadsetAction::ToggleHold, HeadsetAction::HangUp]
        );
        // Each headset got the idle lamps, then the in-call lamps.
        assert_eq!(a.borrow().writes.len(), 2);
        assert_eq!(b.borrow().writes.len(), 2);
    }

    #[test]
    fn a_device_that_errors_on_read_is_detached() {
        let mut bus = FakeBus::default();
        let log = bus.plug("hs-1", DESC);
        let mut hub = Hub::new();
        hub.tick(&mut bus, IDLE);
        log.borrow_mut().reads.push(Err(()));
        assert_eq!(hub.tick(&mut bus, IDLE).attached, 0);
    }

    #[test]
    fn report_id_devices_decode_by_their_first_byte() {
        // Same buttons, but the device prefixes reports with id 3.
        let desc = [
            0x05, 0x0B, 0x85, 0x03, 0x09, 0x2F, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x01,
            0x81, 0x02,
        ];
        let mut bus = FakeBus::default();
        let log = bus.plug("id", &desc);
        let mut hub = Hub::new();
        let call = CallState {
            phase: CallPhase::InCall,
            ..IDLE
        };
        hub.tick(&mut bus, call);
        log.borrow_mut().reads.push(Ok(Some(vec![3, 0b1])));
        assert_eq!(
            hub.tick(&mut bus, call).actions,
            vec![HeadsetAction::ToggleMute]
        );
        // A report for another id is not this button.
        log.borrow_mut().reads.push(Ok(Some(vec![4, 0b1])));
        assert!(hub.tick(&mut bus, call).actions.is_empty());
    }

    /// A headset whose hook switch and mute are momentary controls: the Input
    /// main item has No Preferred State (0x22), so the release reports 0. The
    /// lamps are the same as `DESC`.
    const MOMENTARY_DESC: &[u8] = &[
        0x05, 0x0B, 0x09, 0x20, 0x09, 0x2F, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x02, 0x81,
        0x22, 0x95, 0x06, 0x81, 0x03, 0x05, 0x08, 0x09, 0x17, 0x09, 0x18, 0x95, 0x02, 0x91, 0x02,
        0x95, 0x06, 0x91, 0x03,
    ];

    #[test]
    fn a_momentary_hook_answers_once_and_its_release_is_not_a_reject() {
        // Press (bit 0 = 1) then the spring back to 0, in one tick, while
        // ringing: one Answer, and no Reject from the release.
        let mut bus = FakeBus::default();
        let log = bus.plug("toggle", MOMENTARY_DESC);
        let mut hub = Hub::new();
        hub.tick(&mut bus, RINGING);
        log.borrow_mut().reads.push(Ok(Some(vec![0b01])));
        log.borrow_mut().reads.push(Ok(Some(vec![0b00])));
        assert_eq!(
            hub.tick(&mut bus, RINGING).actions,
            vec![HeadsetAction::Answer]
        );
    }

    #[test]
    fn a_momentary_hook_hangs_up_on_its_press_during_a_call() {
        let mut bus = FakeBus::default();
        let log = bus.plug("toggle", MOMENTARY_DESC);
        let mut hub = Hub::new();
        let call = CallState {
            phase: CallPhase::InCall,
            ..IDLE
        };
        hub.tick(&mut bus, call);
        log.borrow_mut().reads.push(Ok(Some(vec![0b01])));
        log.borrow_mut().reads.push(Ok(Some(vec![0b00])));
        assert_eq!(
            hub.tick(&mut bus, call).actions,
            vec![HeadsetAction::HangUp]
        );
    }

    #[test]
    fn a_level_hook_rejects_when_it_is_replaced_while_ringing() {
        // The level device from DESC: lifting answers, replacing rejects.
        let mut bus = FakeBus::default();
        let log = bus.plug("level", DESC);
        let mut hub = Hub::new();
        hub.tick(&mut bus, RINGING);
        log.borrow_mut().reads.push(Ok(Some(vec![0b001])));
        log.borrow_mut().reads.push(Ok(Some(vec![0b000])));
        assert_eq!(
            hub.tick(&mut bus, RINGING).actions,
            vec![HeadsetAction::Answer, HeadsetAction::Reject]
        );
    }
}
