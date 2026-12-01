//! Call control from a telephony headset (USB HID, Telephony usage page 0x0B):
//! the hook switch answers and hangs up, Phone Mute mutes, Flash and Hold hold,
//! and the headset's lamps follow the call.
//!
//! Off by default. While it is on, a worker polls the bus about four times a
//! second: it attaches headsets as they are plugged in, reads their buttons and
//! pushes lamp reports. With no headset plugged in the worker does nothing but
//! list devices, and only devices whose top-level usage is Telephony are ever
//! opened, so keyboards and mice are not touched.
//!
//! The frontend owns the call state and performs the actions; this module only
//! reports what the buttons asked for (`headset-action` events) and takes the
//! call state from `headset_set_call_state`.

pub mod descriptor;
pub mod hub;
pub mod telephony;

#[cfg(not(test))]
mod backend;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use serde::Deserialize;
use tauri::{AppHandle, State};

use hub::{HidBus, Hub};
use telephony::{CallPhase, CallState, HeadsetAction};

/// Event carrying a [`HeadsetAction`] string, e.g. `"toggleMute"`.
#[cfg(not(test))]
pub const ACTION_EVENT: &str = "headset-action";
pub const TICK: Duration = Duration::from_millis(250);

/// The call state as the frontend sends it.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallDto {
    pub phase: PhaseDto,
    pub muted: bool,
    pub held: bool,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PhaseDto {
    Idle,
    Ringing,
    InCall,
}

impl From<CallDto> for CallState {
    fn from(d: CallDto) -> Self {
        CallState {
            phase: match d.phase {
                PhaseDto::Idle => CallPhase::Idle,
                PhaseDto::Ringing => CallPhase::Ringing,
                PhaseDto::InCall => CallPhase::InCall,
            },
            muted: d.muted,
            held: d.held,
        }
    }
}

/// Runs the hub on a worker thread while the setting is on.
#[derive(Default)]
pub struct HeadsetControl {
    call: Arc<Mutex<CallState>>,
    worker: Mutex<Option<Worker>>,
}

struct Worker {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

impl HeadsetControl {
    pub fn set_call(&self, state: CallState) {
        *self.call.lock().unwrap_or_else(|p| p.into_inner()) = state;
    }

    pub fn set_enabled(&self, app: AppHandle, enabled: bool) {
        let mut worker = self.worker.lock().unwrap_or_else(|p| p.into_inner());
        match (enabled, worker.is_some()) {
            (true, false) => *worker = Some(self.spawn(app)),
            (false, true) => {
                if let Some(w) = worker.take() {
                    w.stop.store(true, Ordering::SeqCst);
                    // Not joined: the loop exits within one tick, and a stuck
                    // HID read must not block the UI thread that turned it off.
                    drop(w.handle);
                }
            }
            _ => {}
        }
    }

    #[cfg(not(test))]
    fn spawn(&self, app: AppHandle) -> Worker {
        let stop = Arc::new(AtomicBool::new(false));
        let call = self.call.clone();
        let flag = stop.clone();
        use tauri::Emitter;
        let handle = std::thread::Builder::new()
            .name("headset-hid".into())
            .spawn(move || {
                let mut bus = match backend::HidApiBus::new() {
                    Ok(bus) => bus,
                    Err(e) => {
                        log::warn!("headset control unavailable: {e}");
                        return;
                    }
                };
                run(&mut bus, &call, &flag, |action| {
                    if let Err(e) = app.emit(ACTION_EVENT, action) {
                        log::warn!("headset action not delivered: {e}");
                    }
                });
            })
            .expect("spawn headset worker");
        Worker { stop, handle }
    }

    #[cfg(test)]
    fn spawn(&self, _app: AppHandle) -> Worker {
        unreachable!("the worker needs a Tauri app; tests drive `run` directly")
    }
}

/// The worker loop: tick the hub until `stop` is set. Split out so it runs with
/// a fake bus.
pub fn run(
    bus: &mut dyn HidBus,
    call: &Mutex<CallState>,
    stop: &AtomicBool,
    mut emit: impl FnMut(HeadsetAction),
) {
    let mut hub = Hub::new();
    while !stop.load(Ordering::SeqCst) {
        let state = *call.lock().unwrap_or_else(|p| p.into_inner());
        for action in hub.tick(bus, state).actions {
            emit(action);
        }
        std::thread::sleep(TICK);
    }
}

#[tauri::command]
pub fn headset_set_enabled(enabled: bool, app: AppHandle, control: State<'_, HeadsetControl>) {
    control.set_enabled(app, enabled);
}

#[tauri::command]
pub fn headset_set_call_state(call: CallDto, control: State<'_, HeadsetControl>) {
    control.set_call(call.into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_call_dto_maps_to_the_call_state() {
        let dto: CallDto =
            serde_json::from_str(r#"{"phase":"inCall","muted":true,"held":false}"#).unwrap();
        assert_eq!(
            CallState::from(dto),
            CallState {
                phase: CallPhase::InCall,
                muted: true,
                held: false
            }
        );
    }

    #[test]
    fn an_unknown_phase_is_refused_not_guessed() {
        assert!(serde_json::from_str::<CallDto>(
            r#"{"phase":"dialing","muted":false,"held":false}"#
        )
        .is_err());
    }

    struct Empty;
    impl HidBus for Empty {
        fn enumerate(&mut self) -> Vec<hub::DeviceInfo> {
            Vec::new()
        }
        fn open(&mut self, _: &str) -> Option<Box<dyn hub::HidPort>> {
            None
        }
    }

    #[test]
    fn the_worker_loop_stops_when_asked() {
        let call = Mutex::new(CallState::default());
        let stop = AtomicBool::new(true);
        let mut emitted = 0;
        run(&mut Empty, &call, &stop, |_| emitted += 1);
        assert_eq!(emitted, 0);
    }
}
